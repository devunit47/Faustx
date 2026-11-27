use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use faustx_core::CoreService;
use faustx_core::http::{HttpTransport, UreqTransport};
use faustx_data::Catalog;
use serde_json::{Value, json};

mod tools;

const PROTOCOL_VERSION: &str = "2025-11-25";
const SAVED_FILE: &str = "saved-trades.json";
const HISTORY_FILE: &str = "search-history.json";
const RATES_FILE: &str = "custom-rates.json";

/// A synchronous JSON-RPC server for one MCP stdio connection.
#[derive(Debug)]
pub struct McpServer {
    core: CoreService,
    data_dir: PathBuf,
}

impl McpServer {
    /// Opens the local catalog and installs the default HTTP transport.
    ///
    /// # Errors
    /// Returns an error if an existing catalog is unreadable or invalid.
    pub fn new(data_dir: impl Into<PathBuf>) -> io::Result<Self> {
        Self::with_transport(data_dir, Arc::new(UreqTransport::default()))
    }

    /// Opens the local catalog and installs a caller-provided transport.
    ///
    /// # Errors
    /// Returns an error if an existing catalog is unreadable or invalid.
    pub fn with_transport(
        data_dir: impl Into<PathBuf>,
        transport: Arc<dyn HttpTransport>,
    ) -> io::Result<Self> {
        let data_dir = data_dir.into();
        let catalog = match File::open(data_dir.join("catalog.json")) {
            Ok(file) => Catalog::read_json(io::BufReader::new(file))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Catalog::builtin_seed(),
            Err(error) => return Err(error),
        };
        let core =
            CoreService::with_transport(catalog, transport, Some(data_dir.join("exchange-cache")));
        Ok(Self { core, data_dir })
    }

    /// Handles a single JSON-RPC message. Notifications do not emit output.
    #[must_use]
    pub fn handle_json_line(&mut self, line: &str) -> Option<String> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Some(rpc_error(&Value::Null, -32700, "Parse error").to_string());
        };
        let id = &message["id"];
        let Some(method) = message["method"].as_str().filter(|method| {
            message["jsonrpc"] == "2.0"
                && !method.is_empty()
                && (id.is_null() || id.is_string() || id.is_number())
        }) else {
            return Some(rpc_error(&Value::Null, -32600, "Invalid Request").to_string());
        };
        if id.is_null() || method == "notifications/initialized" {
            return None;
        }
        let empty = json!({});
        let params = message.get("params").unwrap_or(&empty);
        let outcome = if params.is_object() {
            self.dispatch(method, params)
        } else {
            Err((-32602, "params must be an object".to_owned()))
        };
        let response = match outcome {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, error)) => rpc_error(id, code, &error),
        };
        Some(response.to_string())
    }

    fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value, (i32, String)> {
        match method {
            "initialize" => {
                let requested = params["protocolVersion"]
                    .as_str()
                    .ok_or_else(|| (-32602, "protocolVersion must be a string".to_owned()))?;
                let version = match requested {
                    "2025-06-18" | PROTOCOL_VERSION => requested,
                    _ => PROTOCOL_VERSION,
                };
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "faustx-mcp", "version": env!("CARGO_PKG_VERSION")}
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools::definitions()})),
            "tools/call" => {
                let name = params["name"]
                    .as_str()
                    .ok_or_else(|| (-32602, "name must be a string".to_owned()))?;
                let empty = json!({});
                let arguments = params.get("arguments").unwrap_or(&empty);
                if !arguments.is_object() {
                    return Err((-32602, "arguments must be an object".to_owned()));
                }
                match self.call_tool(name, arguments.clone()) {
                    Ok(value) => Ok(json!({
                        "content": [{"type": "text", "text": value.to_string()}],
                        "structuredContent": value,
                        "isError": false
                    })),
                    Err(tools::ToolError::Invalid(message)) => Err((-32602, message)),
                    Err(tools::ToolError::Execution(message)) => Ok(json!({
                        "content": [{"type": "text", "text": message}],
                        "isError": true
                    })),
                }
            }
            _ => Err((-32601, "Method not found".to_owned())),
        }
    }

    fn reload_if_present<T>(
        &mut self,
        file: &str,
        load: impl FnOnce(&mut CoreService, &Path) -> Result<(), T>,
    ) -> Result<(), tools::ToolError>
    where
        T: std::fmt::Display,
    {
        let path = self.data_dir.join(file);
        match fs::metadata(&path) {
            Ok(_) => load(&mut self.core, &path).map_err(tools::ToolError::execution),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(tools::ToolError::execution(error)),
        }
    }
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
