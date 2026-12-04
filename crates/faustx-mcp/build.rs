#[path = "../windows_resources.rs"]
mod windows_resources;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    windows_resources::embed("faustx-mcp", "Faustx MCP Server", "", |_| Ok(()))
}
