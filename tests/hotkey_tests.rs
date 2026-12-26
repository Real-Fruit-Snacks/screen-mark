use global_hotkey::hotkey::{Code, Modifiers};
use screen_mark::hotkey::{parse_binding, GlobalHotkeys, Status};
use screen_mark::keys::KeyId;

#[test]
fn parse_default_binding() {
    let (mods, code) = parse_binding("Ctrl+Shift+S").expect("default binding parses");
    assert!(mods.contains(Modifiers::CONTROL));
    assert!(mods.contains(Modifiers::SHIFT));
    assert_eq!(code, Code::KeyS);
}

#[test]
fn parse_is_case_insensitive_and_trims() {
    let (mods, code) = parse_binding("ctrl + ALT + p").expect("messy binding parses");
    assert!(mods.contains(Modifiers::CONTROL));
    assert!(mods.contains(Modifiers::ALT));
    assert_eq!(code, Code::KeyP);
}

#[test]
fn parse_digits() {
    let (mods, code) = parse_binding("Ctrl+Shift+1").expect("digit binding parses");
    assert!(mods.contains(Modifiers::CONTROL));
    assert_eq!(code, Code::Digit1);

    let (_, code) = parse_binding("Alt+0").expect("digit 0 parses");
    assert_eq!(code, Code::Digit0);
}

#[test]
fn parse_function_keys_and_printscreen() {
    let (_, code) = parse_binding("Super+F5").expect("F-key parses");
    assert_eq!(code, Code::F5);
    let (_, code) = parse_binding("PrintScreen").expect("PrintScreen parses");
    assert_eq!(code, Code::PrintScreen);
}

#[test]
fn parse_rejects_garbage() {
    assert!(parse_binding("").is_err());
    assert!(parse_binding("Ctrl+Shift").is_err()); // modifiers only
    assert!(parse_binding("Ctrl+Banana").is_err());
    assert!(parse_binding("Ctrl+!").is_err());
    // A tool key of 2.0 can be any character; a hotkey can't.
    assert!(parse_binding("#").is_err());
}

// None of these reach the system: a combination that could be registered
// would be taken from whatever else is running.

#[test]
fn a_binding_that_cant_work_says_why_and_an_empty_one_is_no_problem() {
    let mut keys = GlobalHotkeys::new();
    assert_eq!(keys.status(KeyId::Region), Status::Unbound);
    keys.apply(&[
        (KeyId::Region, "Ctrl+Banana".into()),
        (KeyId::Screenshot, "S".into()),
        (KeyId::LastRegion, " ".into()),
    ]);
    for (id, text) in [(KeyId::Region, "Ctrl+Banana"), (KeyId::Screenshot, "S")] {
        let status = keys.status(id);
        assert!(matches!(status, Status::Invalid(_)), "{text}: {status:?}");
        let said = status.describe(text).unwrap();
        assert!(!said.is_empty());
        assert_eq!(keys.binding_text(id), text);
    }
    assert_eq!(keys.status(KeyId::LastRegion), Status::Unbound);
    assert_eq!(Status::Unbound.describe(""), None);
    assert_eq!(Status::Active.describe("Ctrl+Alt+K"), None);
    assert_eq!(
        Status::Taken.describe("Ctrl+Alt+K").as_deref(),
        Some("Ctrl+Alt+K is taken by another app")
    );
}

#[test]
fn bindings_changed_while_suspended_wait_for_the_resume() {
    let mut keys = GlobalHotkeys::default();
    keys.apply(&[(KeyId::Region, "Ctrl+Banana".into())]);
    keys.suspend();
    keys.suspend();
    assert!(keys.is_suspended());
    // Would be registered at once if it weren't suspended.
    keys.apply(&[(KeyId::Region, "Ctrl+Shift+Alt+F23".into())]);
    assert_ne!(keys.status(KeyId::Region), Status::Active);
    assert_eq!(keys.binding_text(KeyId::Region), "Ctrl+Shift+Alt+F23");
    keys.apply(&[(KeyId::Region, String::new())]);
    keys.resume();
    keys.resume();
    assert!(!keys.is_suspended());
    assert_eq!(keys.status(KeyId::Region), Status::Unbound);
}
