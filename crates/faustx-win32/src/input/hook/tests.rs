use global_hotkey::hotkey::{Code, HotKey};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_CANCEL, VK_F1, VK_MENU, VK_OEM_102, VK_PAUSE, VK_TAB,
};

use super::*;
use proptest::prelude::*;

fn unexpected_key_query(_: u16) -> Option<Modifiers> {
    unreachable!("this event must not query the async key state");
}

proptest! {
#[test]
fn prop_key_capture_emits_once(trigger in 1_u16..256, repeats in 0..100) {
    let (sender, mut commands) = futures::channel::mpsc::unbounded();
    let mut state = HookState {
        config: Arc::default(),
        sender,
        captured: None,
    };
    state.capture_on_release(trigger, Command::SyncChatShortcuts);
    // Pause/Break may have no release event, so their command must run immediately.
    let immediate = trigger == VK_PAUSE.0 || trigger == VK_CANCEL.0;
    if immediate {
        assert!(matches!(commands.try_recv(), Ok(Command::SyncChatShortcuts)));
        assert!(state.captured.is_none());
    }
    for _ in 0..repeats {
        assert_eq!(state.handle(u32::from(trigger), false, unexpected_key_query), !immediate);
    }
    assert!(commands.try_recv().is_err());
    assert_eq!(state.handle(u32::from(trigger), true, unexpected_key_query), !immediate);
    if !immediate {
        assert!(matches!(commands.try_recv(), Ok(Command::SyncChatShortcuts)));
    }
    assert!(!state.handle(u32::from(trigger), true, unexpected_key_query));
    assert!(commands.try_recv().is_err());
}
}

proptest! {
    // f033d82: ordinary keyboard traffic never queries input state or emits a command.
    #[test]
    fn prop_unregistered_keys_do_not_query_input_state(vk in any::<u32>(), released in any::<bool>()) {
        let (sender, mut commands) = futures::channel::mpsc::unbounded();
        let mut state = HookState { config: Arc::default(), sender, captured: None };
        prop_assert!(!state.handle(vk, released, unexpected_key_query));
        prop_assert!(commands.try_recv().is_err());
    }
}

#[test]
fn detects_clicks_outside_price_window_and_its_popups() {
    let rect = RECT {
        left: -100,
        top: 20,
        right: 100,
        bottom: 400,
    };
    let inside = POINT { x: -100, y: 20 };
    let outside = POINT { x: 100, y: 20 };
    assert!(!is_outside_click_point(rect, inside, || false));
    assert!(is_outside_click_point(rect, outside, || false));
    assert!(!is_outside_click_point(rect, outside, || true));
}

#[test]
fn appraisal_emits_the_exact_pin_mode_on_press_and_swallows_repeat_and_release()
-> Result<(), String> {
    let (sender, mut commands) = futures::channel::mpsc::unbounded();
    let mut state = HookState {
        config: Arc::new(HookConfig::default()),
        sender,
        captured: None,
    };
    let alt = Modifiers::ALT;
    let ctrl_alt = Modifiers::CONTROL | alt;
    let shortcut = |modifiers| HookShortcut::try_from(HotKey::new(Some(modifiers), Code::KeyD));
    state
        .config
        .set_shortcuts(shortcut(alt)?, Some(shortcut(ctrl_alt)?));
    let trigger = u32::from(b'D');
    assert!(!state.handle(trigger, false, |_| Some(ctrl_alt | Modifiers::SHIFT)));
    assert!(!state.handle(trigger, false, |_| None));
    for (modifiers, pinned) in [(alt, true), (ctrl_alt, false)] {
        assert!(state.handle(trigger, false, |_| Some(modifiers)));
        assert!(
            matches!(commands.try_recv(), Ok(Command::Hotkey(press)) if press.pinned == pinned)
        );
        assert!(state.handle(trigger, false, unexpected_key_query));
        assert!(commands.try_recv().is_err());
        assert!(state.handle(trigger, true, unexpected_key_query));
        assert!(commands.try_recv().is_err());
        assert!(!state.handle(trigger, true, unexpected_key_query));
    }
    state.config.set_shortcuts(shortcut(alt)?, None);
    assert!(!state.handle(trigger, false, |_| Some(ctrl_alt)));
    Ok(())
}

#[test]
fn conditional_capture_accepts_both_games_and_overlay_only() {
    for game in [GameVersion::Poe1, GameVersion::Poe2] {
        assert!(allowed_foreground(true, Some(game), false));
    }
    assert!(allowed_foreground(true, None, true));
    assert!(!allowed_foreground(true, None, false));
    assert!(allowed_foreground(false, None, false));
}

#[test]
fn captures_only_the_assigned_main_window_key_with_poe_only_enabled() {
    let (sender, mut commands) = futures::channel::mpsc::unbounded();
    let mut state = HookState {
        config: Arc::new(HookConfig::default()),
        sender,
        captured: None,
    };
    state.config.poe_only.store(true, Relaxed);
    let trigger = u16::from(b'F');
    let modifiers = Modifiers::CONTROL;
    assert!(!state.handle(u32::from(trigger), false, unexpected_key_query));
    state.config.set_main_window_shortcut(Some(HookShortcut {
        vk: trigger,
        modifiers,
    }));
    assert!(!state.handle(u32::from(trigger), false, |_| Some(
        modifiers | Modifiers::SHIFT
    )));
    assert!(state.handle(u32::from(trigger), false, |_| Some(modifiers)));
    assert!(commands.try_recv().is_err());
    assert!(state.handle(u32::from(trigger), true, unexpected_key_query));
    assert!(matches!(commands.try_recv(), Ok(Command::ShowOverlay)));
}

#[test]
fn registered_vks_follow_all_shortcut_updates() {
    let config = HookConfig::default();
    let shortcut = |vk| HookShortcut {
        vk,
        modifiers: Modifiers::CONTROL,
    };
    let primary = VK_TAB.0;
    let companion = u16::from(b'D');
    let main = VK_F1.0 + 19;
    let chat = VK_OEM_102.0;
    assert!(
        [primary, companion, main, chat]
            .into_iter()
            .all(|vk| !config.is_registered(vk))
    );

    config.set_shortcuts(shortcut(primary), Some(shortcut(companion)));
    config.set_main_window_shortcut(Some(shortcut(main)));
    config.set_chat_shortcuts(vec![
        (shortcut(chat), Arc::from("/exit")),
        (shortcut(companion), Arc::from("/hideout")),
    ]);
    assert!(
        [primary, companion, main, chat]
            .into_iter()
            .all(|vk| config.is_registered(vk))
    );

    config.set_shortcuts(shortcut(chat), None);
    config.set_main_window_shortcut(None);
    assert!(!config.is_registered(primary));
    assert!(!config.is_registered(main));
    assert!(config.is_registered(companion));
    config.set_chat_shortcuts(Vec::new());
    assert!(!config.is_registered(companion));
    assert!(config.is_registered(chat));
}

#[test]
fn unregistered_keys_return_before_querying_input_state() {
    let (sender, mut commands) = futures::channel::mpsc::unbounded();
    let mut state = HookState {
        config: Arc::default(),
        sender,
        captured: None,
    };
    let trigger = u16::from(b'D');
    state.config.set_shortcuts(
        HookShortcut {
            vk: trigger,
            modifiers: Modifiers::ALT,
        },
        None,
    );
    for vk in [u32::from(VK_MENU.0), u32::from(b'E'), 256, u32::MAX] {
        assert!(!state.handle(vk, false, unexpected_key_query));
    }
    assert!(!state.handle(u32::from(trigger), true, unexpected_key_query));
    assert!(commands.try_recv().is_err());
}
