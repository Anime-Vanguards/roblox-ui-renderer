//! A window's keys and gamepad buttons as the `Enum.KeyCode` names r-interface's input layer takes (`{"type": "key", "key": ...}`).

/// The KeyCode of a key by egui's name for it (`egui::Key::name`, the physical key where the window knows it); None for a
/// key Roblox has no code for.
pub fn key_code(name: &str) -> Option<&'static str> {
    const LETTERS: [&str; 26] = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z"];
    const DIGITS: [&str; 10] = ["Zero", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"];
    const FUNCTIONS: [&str; 15] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15"];
    if let Some(letter) = LETTERS.iter().find(|letter| **letter == name) {
        return Some(letter);
    }
    if let Ok(digit) = name.parse::<usize>()
        && digit < 10
        && name.len() == 1
    {
        return Some(DIGITS[digit]);
    }
    if let Some(function) = FUNCTIONS.iter().find(|function| **function == name) {
        return Some(function);
    }
    Some(match name {
        "Up" => "Up",
        "Down" => "Down",
        "Left" => "Left",
        "Right" => "Right",
        "Escape" => "Escape",
        "Tab" => "Tab",
        "Backspace" => "Backspace",
        "Enter" => "Return",
        "Insert" => "Insert",
        "Delete" => "Delete",
        "Home" => "Home",
        "End" => "End",
        "PageUp" => "PageUp",
        "PageDown" => "PageDown",
        "Space" => "Space",
        "Comma" => "Comma",
        "Minus" => "Minus",
        "Period" => "Period",
        "Plus" => "Plus",
        "Equals" => "Equals",
        "Semicolon" => "Semicolon",
        "Colon" => "Colon",
        "Backslash" => "BackSlash",
        "Slash" => "Slash",
        "OpenBracket" => "LeftBracket",
        "CloseBracket" => "RightBracket",
        "Backtick" => "Backquote",
        "Quote" => "Quote",
        "Questionmark" => "Question",
        _ => return None,
    })
}

/// The modifier keys a window reports as a state rather than as keys (egui's), by the KeyCode a client reports for them:
/// the left one's (a window cannot tell the sides apart).
pub const MODIFIERS: [&str; 3] = ["LeftShift", "LeftControl", "LeftAlt"];

/// A gamepad button's KeyCode, by gilrs' name for it (`format!("{:?}", button)`).
pub fn gamepad_code(name: &str) -> Option<&'static str> {
    Some(match name {
        "South" => "ButtonA",
        "East" => "ButtonB",
        "West" => "ButtonX",
        "North" => "ButtonY",
        "LeftTrigger" => "ButtonL1",
        "LeftTrigger2" => "ButtonL2",
        "RightTrigger" => "ButtonR1",
        "RightTrigger2" => "ButtonR2",
        "LeftThumb" => "ButtonL3",
        "RightThumb" => "ButtonR3",
        "Start" => "ButtonStart",
        "Select" => "ButtonSelect",
        "DPadUp" => "DPadUp",
        "DPadDown" => "DPadDown",
        "DPadLeft" => "DPadLeft",
        "DPadRight" => "DPadRight",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_take_roblox_key_code_names() {
        assert_eq!(key_code("W"), Some("W"));
        assert_eq!(key_code("1"), Some("One"));
        assert_eq!(key_code("Enter"), Some("Return"));
        assert_eq!(key_code("Backtick"), Some("Backquote"));
        assert_eq!(key_code("F12"), Some("F12"));
        assert_eq!(key_code("Copy"), None);
        assert_eq!(gamepad_code("South"), Some("ButtonA"));
        assert_eq!(gamepad_code("Mode"), None);
    }
}
