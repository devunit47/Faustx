mod rates;
mod startup;
mod storage;

use std::collections::BTreeMap;

use faustx_core::http::{HttpError, HttpResponse, HttpTransport};

struct CatalogFixture;

impl HttpTransport for CatalogFixture {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        let body = if url.ends_with("/items") {
            if url.contains("/trade2/") {
                r#"{"result":[{"id":"armour","entries":[{"type":"Poe2 Test Garb"}]}]}"#
            } else {
                r#"{"result":[{"id":"armour","entries":[{"type":"Poe1 Test Garb"}]}]}"#
            }
        } else {
            r#"{"result":[]}"#
        };
        Ok(HttpResponse {
            status: 200,
            headers: BTreeMap::new(),
            body: body.into(),
        })
    }

    fn post_json(&self, _: &str, _: &serde_json::Value) -> Result<HttpResponse, HttpError> {
        Err(HttpError::Transport("Unexpected POST".into()))
    }
}
