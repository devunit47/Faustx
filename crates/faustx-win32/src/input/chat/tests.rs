use super::*;

#[test]
fn chat_sequence_opens_pastes_and_submits_once() {
    assert_eq!(
        chat_keys(),
        [&[VK_RETURN][..], &[VK_LCONTROL, VK_V], &[VK_RETURN]]
    );
    assert!(is_single_chat_command("@Player ありがとうございました！"));
    for command in [
        "",
        "  ",
        "/hideout\n/exit",
        "/hideout\r/exit",
        "/hideout\0",
        "/hideout\u{2028}/exit",
    ] {
        assert!(!is_single_chat_command(command));
    }
}
