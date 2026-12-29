//! Finding a virtual cable among this PC's sound devices.

/// What a sound device is called and how its sound is laid out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    pub id: String,
    pub name: String,
    pub rate: u32,
    pub channels: u16,
    pub bits: u16,
}

impl End {
    /// Its format in the words of Windows' own settings.
    pub fn format(&self) -> String {
        format!(
            "{} channel, {} bit, {} Hz",
            self.channels, self.bits, self.rate
        )
    }
}

/// A virtual cable: what is played into one end comes out of the other,
/// which other programs can choose as their microphone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cable {
    pub input: End,
    pub microphone: End,
}

/// The cables Tiddy knows, by the part of their name in brackets, best
/// first.
const KNOWN: [&str; 2] = ["VB-Audio Virtual Cable", "Steam Streaming Microphone"];

/// The device a name is about: "Steam Streaming Microphone" in "Speakers
/// (Steam Streaming Microphone)", without a number Windows put before it.
fn device(name: &str) -> &str {
    let inner = name
        .strip_suffix(')')
        // What comes before may have brackets of its own.
        .and_then(|name| name.rsplit_once('('))
        .map_or(name, |(_, inner)| inner);
    let rest = inner.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() < inner.len() {
        rest.strip_prefix("- ").unwrap_or(inner)
    } else {
        inner
    }
}

/// Whether `name` is an end of a cable. Its microphone must never be a
/// voice: the mix would be fed back into itself.
pub fn is_cable(name: &str) -> bool {
    KNOWN.contains(&device(name))
}

/// The cables that have both ends on.
pub fn find(outputs: &[End], microphones: &[End]) -> Vec<Cable> {
    let end =
        |ends: &[End], known: &str| ends.iter().find(|end| device(&end.name) == known).cloned();
    KNOWN
        .iter()
        .filter_map(|known| {
            Some(Cable {
                input: end(outputs, known)?,
                microphone: end(microphones, known)?,
            })
        })
        .collect()
}

impl Cable {
    /// Whether sound comes out as it went in. Steam's cable passes samples
    /// on as they are, so ends that are set differently change the speed
    /// and lose sound. VB-CABLE converts.
    pub fn is_ready(&self) -> bool {
        device(&self.input.name) != KNOWN[1] || self.input.format() == self.microphone.format()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(name: &str, rate: u32, channels: u16) -> End {
        End {
            id: name.to_owned(),
            name: name.to_owned(),
            rate,
            channels,
            bits: 32,
        }
    }

    #[test]
    fn a_cable_needs_both_ends_and_the_same_format() {
        let outputs = [
            end("Speakers (Steam Streaming Speakers)", 48_000, 2),
            end("Speakers (2- Steam Streaming Microphone)", 48_000, 2),
        ];
        let mut microphones = vec![end("Microphone (Yeti Classic)", 48_000, 2)];
        assert!(find(&outputs, &microphones).is_empty());
        microphones.push(end("Microphone (Steam Streaming Microphone)", 44_100, 1));
        let found = find(&outputs, &microphones);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].input, outputs[1]);
        assert!(!found[0].is_ready());
        microphones[1] = end("Microphone (Steam Streaming Microphone)", 48_000, 2);
        let cable = &mut find(&outputs, &microphones)[0];
        assert!(cable.is_ready());
        assert_eq!(cable.input.format(), "2 channel, 32 bit, 48000 Hz");
        cable.microphone.bits = 16;
        assert!(!cable.is_ready());
    }

    #[test]
    fn a_cables_own_microphone_is_told_from_a_real_one() {
        assert!(is_cable("CABLE Output (VB-Audio Virtual Cable)"));
        assert!(is_cable("Microphone (Steam Streaming Microphone)"));
        assert!(is_cable("Mix (for others) (Steam Streaming Microphone)"));
        assert!(!is_cable("Microphone (Yeti Classic)"));
    }
}
