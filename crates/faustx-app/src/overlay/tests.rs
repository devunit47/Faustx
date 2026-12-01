use std::time::{Duration, Instant};

use faustx_data::Locale;
use gpui_kit::{point, px};

use super::{
    MAIN_TABS, Tab, chrome::partition_leagues, lookup::lookup_heading_labels,
    main_tab_after_scroll, should_hide_on_blur,
};

#[test]
fn main_tab_tooltips_describe_each_tab_in_both_languages() {
    for tab in MAIN_TABS {
        for (label, tooltip) in [(tab.ja, tab.tooltip_ja), (tab.en, tab.tooltip_en)] {
            assert!(!tooltip.trim().is_empty());
            assert_ne!(label, tooltip);
        }
    }
}

#[test]
fn main_tab_scroll_uses_vertical_then_horizontal_and_wraps() {
    let scroll =
        |tab, return_tab, x, y| main_tab_after_scroll(tab, return_tab, point(px(x), px(y)));
    for (tab, x, y, expected) in [
        (Tab::Exchange, 1., -1., Some(Tab::Saved)),
        (Tab::Saved, -1., 1., Some(Tab::Exchange)),
        (Tab::Saved, -1., 0., Some(Tab::Lookup)),
        (Tab::Lookup, -1., 0., Some(Tab::Whispers)),
        (Tab::Whispers, 1., 0., Some(Tab::Lookup)),
        (Tab::Whispers, 0., -1., Some(Tab::Exchange)),
        (Tab::Exchange, 0., 1., Some(Tab::Whispers)),
        (Tab::Exchange, 0., 0., None),
    ] {
        assert_eq!(scroll(tab, Tab::Exchange, x, y), expected);
    }
    assert_eq!(
        scroll(Tab::Settings, Tab::Saved, 0., -1.),
        Some(Tab::Lookup)
    );
    assert_eq!(
        scroll(Tab::Settings, Tab::Exchange, 0., 1.),
        Some(Tab::Whispers)
    );
    assert_eq!(scroll(Tab::Settings, Tab::Whispers, 0., 0.), None);
}

#[test]
fn translates_the_dictionary_english_column() {
    assert_eq!(lookup_heading_labels(Locale::Ja)[2], "英語");
    assert_eq!(lookup_heading_labels(Locale::En)[2], "English");
}

#[test]
fn keeps_overlay_open_when_browser_launch_causes_blur() {
    let now = Instant::now();
    let mut ignore = now.checked_add(Duration::from_secs(3));
    assert!(!should_hide_on_blur(true, false, false, &mut ignore, now));
    assert!(ignore.is_none());
    // After re-activating and blurring normally, auto-hide resumes.
    assert!(!should_hide_on_blur(false, true, false, &mut ignore, now));
    assert!(should_hide_on_blur(true, false, false, &mut ignore, now));
    // An expired suppression window no longer blocks blur auto-hide.
    let mut expired = Some(now);
    assert!(should_hide_on_blur(
        true,
        false,
        false,
        &mut expired,
        now + Duration::from_secs(1)
    ));
}

#[test]
fn separates_challenge_permanent_and_private_leagues() {
    let (challenge, permanent, private) = partition_leagues(vec![
        "Standard".into(),
        "My League (PL12345)".into(),
        "Hardcore".into(),
        "Mirage".into(),
        "Hardcore Mirage".into(),
        "Ruthless".into(),
        "HC Ruthless".into(),
        "Ruthless Mirage".into(),
        "Dawn of the Hunt".into(),
        "HC Dawn of the Hunt".into(),
        "Standard (PL999)".into(),
        "Private Gauntlet".into(),
        "pl98765".into(),
        "PL123abc".into(),
        "Privately Hosted".into(),
    ]);
    assert_eq!(
        challenge,
        vec![
            "Mirage",
            "Hardcore Mirage",
            "Ruthless Mirage",
            "Dawn of the Hunt",
            "HC Dawn of the Hunt",
            "PL123abc",
            "Privately Hosted",
        ]
    );
    assert_eq!(
        permanent,
        vec!["Standard", "Hardcore", "Ruthless", "HC Ruthless"]
    );
    assert_eq!(
        private,
        [
            "My League (PL12345)",
            "Standard (PL999)",
            "Private Gauntlet",
            "pl98765"
        ]
    );
}
