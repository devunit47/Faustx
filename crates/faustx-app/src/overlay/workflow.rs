use faustx_core::whisper::TradeWhisper;
use gpui_kit::{Div, SharedString, Styled, div};

mod client_log;
mod live_search;
mod stash;
#[cfg(test)]
mod tests;
mod whispers;

pub(super) use client_log::{ClientLogCandidate, client_log_candidates};
pub(super) use stash::stash_view;

pub(super) fn whisper_price(trade: &TradeWhisper) -> Option<String> {
    trade
        .price_amount
        .zip(trade.price_currency.as_deref())
        .map(|(amount, currency)| format!("{amount} {currency}"))
}

fn row_id(action: &str, index: usize) -> SharedString {
    format!("workflow-{action}-{index}").into()
}

fn action_row() -> Div {
    div().flex().flex_wrap().items_center().gap_2()
}
