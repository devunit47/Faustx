use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use faustx_core::releases::{Release, ReleaseClient};
use faustx_win32::open_url_in_browser;
use gpui_kit::{AppContext, Context};

use crate::settings::CheckedRelease;

use super::{Message, Model};

#[derive(Default)]
pub struct UpdateCheck {
    client: Option<Arc<ReleaseClient>>,
    pub checking: bool,
    pub failed: bool,
    pub status: Option<Message>,
}

impl Model {
    pub fn available_release(&self) -> Option<&Release> {
        self.settings
            .updates
            .previous_check()?
            .cache
            .latest
            .as_ref()
            .filter(|release| release.newer_than(env!("CARGO_PKG_VERSION")))
    }

    pub fn check_for_update(&mut self, manual: bool, cx: &mut Context<Self>) {
        let settings = &self.settings.updates;
        let Some(repository) = settings.release_repository().map(str::to_owned) else {
            return;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if self.update_check.checking || (!manual && !settings.startup_check_due(now)) {
            return;
        }
        let cache = settings
            .previous_check()
            .map_or_default(|previous| previous.cache.clone());
        self.update_check.checking = true;
        self.update_check.failed = false;
        self.update_check.status = None;
        log::info!("update check started manual={manual}");
        self.settings.updates.previous = Some(CheckedRelease {
            repository: repository.clone(),
            checked_at: now,
            cache: cache.clone(),
        });
        self.save_settings();
        cx.notify();

        let client = self
            .update_check
            .client
            .get_or_insert_with(|| {
                Arc::new(ReleaseClient::default().with_system_proxy(crate::system_proxy_provider()))
            })
            .clone();
        let check = cx.background_spawn(async move { client.check(&repository, cache) });
        cx.spawn(async move |model, cx| {
            let result = check.await;
            drop(model.update(cx, |model, cx| {
                model.update_check.checking = false;
                match result {
                    Ok(cache) => {
                        if let Some(previous) = &mut model.settings.updates.previous {
                            previous.cache = cache;
                        }
                        if model.available_release().is_none() {
                            model.update_check.status = Some(Message::new(
                                "新しいバージョンは見つかりませんでした",
                                "No newer version found",
                            ));
                        }
                        log::info!(
                            "update check succeeded newer_release={}",
                            model.available_release().is_some()
                        );
                        model.save_settings();
                    }
                    Err(error) => {
                        model.update_check.failed = true;
                        log::warn!("update check failed: {}", update_failure_kind(&error));
                        model.update_check.status = Some(Message::new(
                            format!("更新確認に失敗しました · {error}"),
                            format!("Could not check for updates · {error}"),
                        ));
                    }
                }
                cx.notify();
            }));
        })
        .detach();
    }

    pub fn open_release_page(url: String, cx: &mut Context<Self>) {
        let launch = Self::launch_browser(cx.background_executor(), url, open_url_in_browser);
        cx.spawn(async move |model, cx| {
            if let Err(error) = launch.await {
                drop(model.update(cx, |model, cx| {
                    model.status = Message::new(
                        format!("ブラウザ起動に失敗しました · {error}"),
                        format!("Could not open the browser · {error}"),
                    );
                    cx.notify();
                }));
            }
        })
        .detach();
    }
}

fn update_failure_kind(error: &str) -> &str {
    if let Some(status) = error
        .strip_prefix("HTTP ")
        .and_then(|text| text.split_whitespace().next())
        && status.len() == 3
        && status.bytes().all(|byte| byte.is_ascii_digit())
    {
        status
    } else if error.starts_with("HTTP request timed out") {
        "timeout"
    } else if error.starts_with("HTTP transport:") {
        "transport"
    } else {
        "invalid response or local state"
    }
}
