use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::Locale;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WhisperDirection {
    Incoming,
    Outgoing,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TradeWhisper {
    pub direction: WhisperDirection,
    pub player: String,
    pub item_name: String,
    pub price_amount: Option<f64>,
    pub price_currency: Option<String>,
    pub league: Option<String>,
    pub stash_tab: Option<String>,
    pub position: Option<(u32, u32)>,
    pub raw_message: String,
    pub locale: Locale,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_timestamp: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AreaEvent {
    pub player: String,
    pub joined: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", content = "event", rename_all = "snake_case")]
pub enum ClientLogEvent {
    TradeWhisper(TradeWhisper),
    IncomingWhisper { player: String, message: String },
    Area(AreaEvent),
}

/// Parses trade whispers and area notifications from a single Client.txt line.
#[must_use]
pub fn parse_client_log_line(line: &str) -> Option<ClientLogEvent> {
    let line = line.trim().trim_start_matches('\u{feff}');
    let (body, prefix) = if line.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && let Some((prefix, log)) = line.split_once("[INFO Client")
    {
        (log.split_once("] ")?.1, prefix)
    } else {
        (line, "")
    };
    let body = body.trim();
    if body.starts_with('@') {
        let (direction, player, message) = whisper_parts(body)?;
        return parse_whisper(direction, player, message, log_timestamp(prefix))
            .map(ClientLogEvent::TradeWhisper)
            .or_else(|| {
                (direction == WhisperDirection::Incoming).then(|| ClientLogEvent::IncomingWhisper {
                    player: player.to_owned(),
                    message: message.to_owned(),
                })
            });
    }
    let body = body.strip_prefix(": ").unwrap_or(body);
    for (suffix, joined) in [
        (" has joined the area.", true),
        (" has left the area.", false),
        ("がエリアに入りました", true),
        ("がエリアから離れました", false),
    ] {
        if let Some(player) = body
            .trim_end_matches('。')
            .strip_suffix(suffix)
            .or_else(|| body.trim_end_matches('.').strip_suffix(suffix))
        {
            return Some(ClientLogEvent::Area(AreaEvent {
                player: parse_player(player)?.to_owned(),
                joined,
            }));
        }
    }
    None
}

fn log_timestamp(prefix: &str) -> Option<&str> {
    let timestamp = prefix.get(..19)?;
    let valid = timestamp
        .bytes()
        .enumerate()
        .all(|(index, byte)| match index {
            4 | 7 => byte == b'/',
            10 => byte == b' ',
            13 | 16 => byte == b':',
            _ => byte.is_ascii_digit(),
        });
    valid.then_some(timestamp)
}

fn parse_player(player: &str) -> Option<&str> {
    let player = player.trim();
    let player = if let Some(guild) = player.strip_prefix('<') {
        guild.split_once('>')?.1.trim()
    } else {
        player
    };
    valid_player(player).then_some(player)
}

fn valid_player(player: &str) -> bool {
    !player.is_empty()
        && player
            .chars()
            .all(|character| character.is_alphanumeric() || matches!(character, '_' | '-'))
}

fn whisper_parts(line: &str) -> Option<(WhisperDirection, &str, &str)> {
    let (direction, rest) = [
        ("@From ", WhisperDirection::Incoming),
        ("@To ", WhisperDirection::Outgoing),
    ]
    .into_iter()
    .find_map(|(prefix, direction)| line.strip_prefix(prefix).map(|rest| (direction, rest)))?;
    let (player, message) = rest.split_once(':')?;
    let message = message.trim();
    if message.is_empty() {
        return None;
    }
    Some((direction, parse_player(player)?, message))
}

fn parse_whisper(
    direction: WhisperDirection,
    player: &str,
    raw_message: &str,
    timestamp: Option<&str>,
) -> Option<TradeWhisper> {
    let (message, stash_tab, position) = split_stash(raw_message);
    let (locale, item, price, league) = if let Some((item, price, league)) = parse_english(message)
    {
        (Locale::En, item, price, league)
    } else {
        let (item, price, league) = parse_japanese(message)?;
        (Locale::Ja, item, price, league)
    };
    let item = item.trim();
    if item.is_empty() {
        return None;
    }
    let price = price.and_then(parse_price);
    Some(TradeWhisper {
        direction,
        player: player.to_owned(),
        item_name: item.to_owned(),
        price_amount: price.map(|(amount, _)| amount),
        price_currency: price.map(|(_, currency)| currency.to_owned()),
        league: league
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        stash_tab: stash_tab.map(str::to_owned),
        position,
        raw_message: raw_message.to_owned(),
        locale,
        log_timestamp: timestamp.map(str::to_owned),
    })
}

type TradeParts<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

fn parse_english(message: &str) -> Option<TradeParts<'_>> {
    let body = [
        "Hi, I would like to buy your ",
        "Hi, I'd like to buy your ",
        "Hi, I’d like to buy your ",
    ]
    .into_iter()
    .find_map(|prefix| message.strip_prefix(prefix))?;
    let (details, league) = body
        .trim_end_matches('.')
        .rsplit_once(" in ")
        .map_or((body, None), |(details, league)| (details, Some(league)));
    if let Some((item, price)) = details
        .rsplit_once(" listed for ")
        .or_else(|| details.rsplit_once(" for my "))
    {
        return Some((item, Some(price), league));
    }
    Some((details, None, league))
}

fn parse_japanese(message: &str) -> Option<TradeParts<'_>> {
    let body = message
        .strip_prefix("こんにちは")
        .or_else(|| message.strip_prefix("こんにちわ"))?
        .trim_start_matches(['、', '。', '！', '!', ',', ' '])
        .trim_end_matches(['。', '.']);
    let body = [
        "を購入したいです",
        "を買いたいです",
        "を購入希望です",
        "を購入したいと思います",
    ]
    .into_iter()
    .find_map(|suffix| body.strip_suffix(suffix))?;
    let (details, item) = body.split_once("あなたの")?;
    let details = details.trim();
    if let Some((market, _)) = details
        .split_once("で出品されている")
        .or_else(|| details.split_once("で出品している"))
        .or_else(|| details.split_once("で販売されている"))
    {
        let (league, price) = market
            .split_once("で")
            .map_or((None, market), |(league, price)| (Some(league), price));
        return Some((item, Some(price), league));
    }
    let league = details.strip_suffix("で");
    if let Some((item, payment)) = item.rsplit_once("を私の")
        && let Some(price) = payment.strip_suffix("で")
    {
        return Some((item, Some(price), league));
    }
    Some((item, None, league))
}

fn parse_price(text: &str) -> Option<(f64, &str)> {
    let (amount, currency) = text.trim().split_once(char::is_whitespace)?;
    let amount: f64 = amount.replace(',', "").parse().ok()?;
    let currency = currency.trim();
    (amount.is_finite() && amount > 0.0 && !currency.is_empty()).then_some((amount, currency))
}

fn split_stash(message: &str) -> (&str, Option<&str>, Option<(u32, u32)>) {
    let message = message.trim_end_matches(['。', '.']);
    for (open, end, close) in [
        (" (stash tab \"", '"', ')'),
        ("（スタッシュタブ「", '」', '）'),
        (" (スタッシュタブ「", '」', ')'),
        ("（スタッシュタブ \"", '"', '）'),
    ] {
        let Some((body, stash)) = message.rsplit_once(open) else {
            continue;
        };
        // Use the closing label followed by the position separator. A tab can contain quotes.
        let Some(stash) = stash.strip_suffix(close) else {
            continue;
        };
        let (label, position) = if let Some((label, position)) = stash.rsplit_once(end) {
            (Some(label), parse_position(position))
        } else {
            (None, None)
        };
        return (body.trim_end(), label, position);
    }
    (message, None, None)
}

fn parse_position(text: &str) -> Option<(u32, u32)> {
    let (x, y) = text
        .split_once("left")
        .and_then(|(_, rest)| rest.split_once(", top"))
        .or_else(|| {
            let (_, rest) = text.split_once('左')?;
            let (x, y) = rest.split_once('上')?;
            Some((x.trim_end_matches(['、', '，', ',', ' ']), y))
        })?;
    Some((parse_coordinate(x)?, parse_coordinate(y)?))
}

fn parse_coordinate(text: &str) -> Option<u32> {
    text.trim()
        .chars()
        .map(|c| {
            if ('０'..='９').contains(&c) {
                char::from_u32(u32::from(c) - u32::from('０') + u32::from('0')).unwrap_or(c)
            } else {
                c
            }
        })
        .collect::<String>()
        .parse()
        .ok()
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WhisperAction {
    Invite,
    Trade,
    Thanks,
    Wait,
    Sold,
    Kick,
}

/// Returns a command for manual pasting, or an empty string for an invalid player name.
#[must_use]
pub fn format_chat_command(player: &str, action: WhisperAction, locale: Locale) -> String {
    if !valid_player(player) {
        return String::new();
    }
    match (action, locale) {
        (WhisperAction::Invite, _) => format!("/invite {player}"),
        (WhisperAction::Trade, _) => format!("/tradewith {player}"),
        (WhisperAction::Kick, _) => format!("/kick {player}"),
        (WhisperAction::Thanks, Locale::En) => format!("@{player} Thanks!"),
        (WhisperAction::Thanks, Locale::Ja) => format!("@{player} ありがとうございました！"),
        (WhisperAction::Wait, Locale::En) => format!("@{player} One moment, please."),
        (WhisperAction::Wait, Locale::Ja) => format!("@{player} 少々お待ちください。"),
        (WhisperAction::Sold, Locale::En) => format!("@{player} Sorry, already sold."),
        (WhisperAction::Sold, Locale::Ja) => format!("@{player} すみません、売却済みです。"),
    }
}

const ANCHOR_BYTES: usize = 4 * 1024;
const POLL_BYTES: usize = 256 * 1024;

#[derive(Debug)]
pub struct ClientLogTailer {
    path: PathBuf,
    created: Option<SystemTime>,
    missing: bool,
    offset: u64,
    anchor: Vec<u8>,
    pending: Vec<u8>,
    skip_partial_line: bool,
}

impl ClientLogTailer {
    /// Opens an existing log and starts at its current end.
    ///
    /// # Errors
    /// Returns an error if the file cannot be opened or read.
    pub fn new(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let mut file = File::open(&path)?;
        let created = file.metadata()?.created().ok();
        let offset = file.seek(SeekFrom::End(0))?;
        let anchor = read_anchor(&mut file, offset)?;
        let skip_partial_line = anchor.last().is_some_and(|byte| *byte != b'\n');
        Ok(Self {
            path,
            created,
            missing: false,
            offset,
            anchor,
            pending: Vec::new(),
            skip_partial_line,
        })
    }

    /// Reads appended complete lines. After rotation, starts at the new end.
    ///
    /// # Errors
    /// Returns a filesystem error without advancing the cursor on failure.
    pub fn poll_events(&mut self) -> io::Result<Vec<ClientLogEvent>> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.missing = true;
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        let created = metadata.created().ok();
        if self.missing
            || self.created != created
            || metadata.len() < self.offset
            || read_anchor(&mut file, self.offset)? != self.anchor
        {
            log::info!("Client.txt rotation, truncation or replacement detected");
            let offset = file.seek(SeekFrom::End(0))?;
            let anchor = read_anchor(&mut file, offset)?;
            self.offset = offset;
            self.skip_partial_line = anchor.last().is_some_and(|byte| *byte != b'\n');
            self.anchor = anchor;
            self.created = created;
            self.missing = false;
            self.pending.clear();
            return Ok(Vec::new());
        }
        // Reading the anchor positioned this handle at the previously read offset.
        let mut bytes = Vec::new();
        (&mut file)
            .take(POLL_BYTES as u64)
            .read_to_end(&mut bytes)?;
        let new_offset = file.stream_position()?;
        if bytes.is_empty() {
            return Ok(Vec::new());
        }

        self.offset = new_offset;
        if let Some(start) = bytes.len().checked_sub(ANCHOR_BYTES) {
            self.anchor.clear();
            self.anchor.extend_from_slice(&bytes[start..]);
        } else {
            let discard = (self.anchor.len() + bytes.len()).saturating_sub(ANCHOR_BYTES);
            drop(self.anchor.drain(..discard));
            self.anchor.extend_from_slice(&bytes);
        }
        self.pending.extend(bytes);
        let mut lines = self.pending.split_inclusive(|byte| *byte == b'\n');
        let mut events = Vec::new();
        let mut consumed = 0;
        let mut processed = 0;
        for line in &mut lines {
            if !line.ends_with(b"\n") {
                break;
            }
            consumed += line.len();
            processed += 1;
            if self.skip_partial_line {
                self.skip_partial_line = false;
            } else if let Some(event) = parse_client_log_line(&String::from_utf8_lossy(line)) {
                events.push(event);
            }
        }
        if processed > 0 {
            log::debug!("Client.txt processed_lines={processed}");
        }
        drop(self.pending.drain(..consumed));
        if self.pending.len() > POLL_BYTES {
            self.pending.clear();
            self.skip_partial_line = true;
        }
        Ok(events)
    }
}

fn read_anchor(file: &mut File, offset: u64) -> io::Result<Vec<u8>> {
    let length = offset.min(ANCHOR_BYTES as u64);
    file.seek(SeekFrom::Start(offset - length))?;
    let mut anchor = Vec::new();
    file.take(length).read_to_end(&mut anchor)?;
    Ok(anchor)
}
