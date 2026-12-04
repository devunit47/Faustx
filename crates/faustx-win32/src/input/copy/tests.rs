use super::*;

#[test]
fn copy_waits_only_for_keys_that_interfere_with_the_attempt() {
    for advanced in [false, true] {
        assert!(copy_keys_released(advanced, |_| false));
        for key in [VK_SHIFT, VK_LWIN, VK_RWIN, VK_C] {
            assert!(!copy_keys_released(advanced, |held| held == key));
        }
        for key in [VK_CONTROL, VIRTUAL_KEY(u16::from(b'D'))] {
            assert!(copy_keys_released(advanced, |held| held == key));
        }
        assert_eq!(
            copy_keys_released(advanced, |held| held == VK_MENU),
            advanced,
        );
    }
}

#[test]
fn copy_modes_choose_the_correct_chords_in_order() {
    assert_eq!(CopyMode::AdvancedWithFallback.attempts(), [true, false]);
    assert_eq!(CopyMode::Normal.attempts(), [false]);
    assert_eq!(CopyMode::ManualOnly.attempts(), [] as [bool; 0]);
    assert_eq!(
        copy_modifiers(true, false, false),
        [Some(VK_LCONTROL), Some(VK_LMENU)]
    );
    assert_eq!(copy_modifiers(true, false, true), [Some(VK_LCONTROL), None]);
    assert_eq!(copy_modifiers(true, true, false), [None, Some(VK_LMENU)]);
    assert_eq!(copy_modifiers(true, true, true), [None, None]);
    assert_eq!(
        copy_modifiers(false, false, false),
        [Some(VK_LCONTROL), None]
    );
    assert_eq!(copy_modifiers(false, true, true), [None, None]);
}
