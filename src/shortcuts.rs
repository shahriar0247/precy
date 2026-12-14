use rdev::{EventType, Key};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub from: Key,
    pub to: Key,
}

pub fn map(profile: Profile, rules: &[Rule], event: EventType, mac: bool) -> EventType {
    match event {
        EventType::KeyPress(key) => rules
            .iter()
            .find(|rule| rule.from == key)
            .map(|rule| EventType::KeyPress(rule.to))
            .unwrap_or_else(|| profile.map(event, mac)),
        EventType::KeyRelease(key) => rules
            .iter()
            .find(|rule| rule.from == key)
            .map(|rule| EventType::KeyRelease(rule.to))
            .unwrap_or_else(|| profile.map(event, mac)),
        other => other,
    }
}

pub struct Mapper {
    profile: Profile,
    rules: Vec<Rule>,
    held: Vec<(Key, Key)>,
}

impl Mapper {
    pub fn new(profile: Profile, rules: Vec<Rule>) -> Self {
        Self {
            profile,
            rules,
            held: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.held.clear();
    }

    pub fn event(&mut self, event: EventType, mac: bool) -> Option<EventType> {
        match event {
            EventType::KeyPress(source) => {
                if let Some((_, target)) = self.held.iter().find(|(key, _)| *key == source) {
                    return Some(EventType::KeyPress(*target));
                }
                let EventType::KeyPress(target) = map(self.profile, &self.rules, event, mac) else {
                    unreachable!()
                };
                let held = self.held.iter().any(|(_, key)| *key == target);
                self.held.push((source, target));
                if held {
                    None
                } else {
                    Some(EventType::KeyPress(target))
                }
            }
            EventType::KeyRelease(source) => {
                let index = self.held.iter().position(|(key, _)| *key == source)?;
                let (_, target) = self.held.remove(index);
                if self.held.iter().any(|(_, key)| *key == target) {
                    None
                } else {
                    Some(EventType::KeyRelease(target))
                }
            }
            other => Some(other),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    #[default]
    Automatic,
    Native,
    AltCommand,
    AltControl,
}

impl Profile {
    pub const ALL: [Self; 4] = [
        Self::Automatic,
        Self::Native,
        Self::AltCommand,
        Self::AltControl,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::Native => "Keep modifiers as sent",
            Self::AltCommand => "Swap Alt and Command / Super",
            Self::AltControl => "Swap Alt and Control",
        }
    }

    pub fn map(self, event: EventType, mac: bool) -> EventType {
        let profile = match self {
            Self::Automatic if mac => Self::AltCommand,
            Self::Automatic => Self::Native,
            other => other,
        };
        let map_key = |key| match (profile, key) {
            (Self::AltCommand, Key::Alt) => Key::MetaLeft,
            (Self::AltCommand, Key::AltGr) => Key::MetaRight,
            (Self::AltCommand, Key::MetaLeft) => Key::Alt,
            (Self::AltCommand, Key::MetaRight) => Key::AltGr,
            (Self::AltControl, Key::Alt) => Key::ControlLeft,
            (Self::AltControl, Key::AltGr) => Key::ControlRight,
            (Self::AltControl, Key::ControlLeft) => Key::Alt,
            (Self::AltControl, Key::ControlRight) => Key::AltGr,
            _ => key,
        };
        match event {
            EventType::KeyPress(key) => EventType::KeyPress(map_key(key)),
            EventType::KeyRelease(key) => EventType::KeyRelease(map_key(key)),
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_overrides_release_the_target_after_both_sources() {
        let mut mapper = Mapper::new(
            Profile::Native,
            vec![Rule {
                from: Key::KeyC,
                to: Key::KeyV,
            }],
        );
        assert_eq!(
            mapper.event(EventType::KeyPress(Key::KeyC), false),
            Some(EventType::KeyPress(Key::KeyV))
        );
        assert_eq!(mapper.event(EventType::KeyPress(Key::KeyV), false), None);
        assert_eq!(mapper.event(EventType::KeyRelease(Key::KeyC), false), None);
        assert_eq!(
            mapper.event(EventType::KeyRelease(Key::KeyV), false),
            Some(EventType::KeyRelease(Key::KeyV))
        );
        assert_eq!(mapper.event(EventType::KeyRelease(Key::KeyV), false), None);
    }

    #[test]
    fn mac_automatic_maps_both_halves_of_alt_chords() {
        assert_eq!(
            Profile::Automatic.map(EventType::KeyPress(Key::Alt), true),
            EventType::KeyPress(Key::MetaLeft)
        );
        assert_eq!(
            Profile::Automatic.map(EventType::KeyRelease(Key::Alt), true),
            EventType::KeyRelease(Key::MetaLeft)
        );
        assert_eq!(
            Profile::Native.map(EventType::KeyPress(Key::Alt), true),
            EventType::KeyPress(Key::Alt)
        );
    }

    #[test]
    fn control_profile_swaps_without_mapping_two_keys_to_one() {
        for key in [
            Key::Alt,
            Key::AltGr,
            Key::ControlLeft,
            Key::ControlRight,
            Key::ShiftLeft,
            Key::KeyT,
        ] {
            let input = EventType::KeyPress(key);
            assert_eq!(
                Profile::AltControl.map(Profile::AltControl.map(input, false), false),
                input
            );
        }
    }
}
