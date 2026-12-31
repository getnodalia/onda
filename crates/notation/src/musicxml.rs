// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing MusicXML 4.0 (partwise), which score editors open.

use std::fmt::Write as _;

use onda_time::PPQ;

use crate::score::{Clef, Element, Head, Kind, Score};

/// Ticks of MusicXML time per quarter note: enough for sixteenths and triplets.
const DIVISIONS: u64 = 12;
const STEPS: [char; 7] = ['C', 'D', 'E', 'F', 'G', 'A', 'B'];

/// One instrument of the score.
pub struct Part {
    pub name: String,
    pub score: Score,
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 has no way to hold the other control characters.
            c if c < ' ' && !matches!(c, '\t' | '\n' | '\r') => {}
            '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

fn duration(length: u64) -> u64 {
    length.saturating_mul(DIVISIONS) / PPQ
}

fn type_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Whole => "whole",
        Kind::Half => "half",
        Kind::Quarter => "quarter",
        Kind::Eighth => "eighth",
        Kind::Sixteenth => "16th",
    }
}

fn letter_and_octave(step: i32) -> (char, i32) {
    let letter = usize::try_from(step.rem_euclid(7)).unwrap_or(0);
    (
        STEPS.get(letter).copied().unwrap_or('C'),
        step.div_euclid(7),
    )
}

struct Place<'a> {
    element: &'a Element,
    previous: Option<&'a Element>,
    next: Option<&'a Element>,
    clef: Clef,
    voice: usize,
    staves: usize,
}

/// Write one `<note>`: a head of a chord, or the rest.
fn note(out: &mut String, place: &Place<'_>, head: Option<(usize, &Head)>) {
    let element = place.element;
    out.push_str("      <note>");
    match head {
        None if element.whole_bar => out.push_str("<rest measure=\"yes\"/>"),
        None => out.push_str("<rest/>"),
        Some((index, head)) => {
            if index > 0 {
                out.push_str("<chord/>");
            }
            let (letter, octave) = letter_and_octave(head.step);
            if place.clef == Clef::Percussion {
                let _ = write!(
                    out,
                    "<unpitched><display-step>{letter}</display-step><display-octave>{octave}</display-octave></unpitched>"
                );
            } else {
                let _ = write!(out, "<pitch><step>{letter}</step>");
                if head.alter != 0 {
                    let _ = write!(out, "<alter>{}</alter>", head.alter);
                }
                let _ = write!(out, "<octave>{octave}</octave></pitch>");
            }
        }
    }
    let _ = write!(
        out,
        "<duration>{}</duration>",
        duration(element.value.length)
    );
    let head = head.map(|(_, head)| head);
    if head.is_some_and(|h| h.tied_from) {
        out.push_str("<tie type=\"stop\"/>");
    }
    if head.is_some_and(|h| h.tied_to) {
        out.push_str("<tie type=\"start\"/>");
    }
    let _ = write!(out, "<voice>{}</voice>", place.voice);
    if !element.whole_bar {
        let _ = write!(out, "<type>{}</type>", type_name(element.value.kind));
        if element.value.dotted {
            out.push_str("<dot/>");
        }
    }
    if let Some(accidental) = head.and_then(|h| h.accidental) {
        let name = match accidental {
            1 => "sharp",
            -1 => "flat",
            _ => "natural",
        };
        let _ = write!(out, "<accidental>{name}</accidental>");
    }
    if element.value.triplet {
        out.push_str(
            "<time-modification><actual-notes>3</actual-notes><normal-notes>2</normal-notes></time-modification>",
        );
    }
    if head.is_some_and(|h| h.cross) {
        out.push_str("<notehead>x</notehead>");
    }
    if place.staves > 1 {
        let _ = write!(out, "<staff>{}</staff>", place.voice);
    }
    if element.beam.is_some() && head.is_some() {
        let same = |other: Option<&Element>| other.is_some_and(|o| o.beam == element.beam);
        let state = match (same(place.previous), same(place.next)) {
            (false, _) => "begin",
            (true, true) => "continue",
            (true, false) => "end",
        };
        let _ = write!(out, "<beam number=\"1\">{state}</beam>");
    }
    if let Some(head) = head
        && (head.tied_from || head.tied_to)
    {
        out.push_str("<notations>");
        if head.tied_from {
            out.push_str("<tied type=\"stop\"/>");
        }
        if head.tied_to {
            out.push_str("<tied type=\"start\"/>");
        }
        out.push_str("</notations>");
    }
    out.push_str("</note>\n");
}

fn part(out: &mut String, index: usize, part: &Part) {
    let score = &part.score;
    let _ = writeln!(out, "  <part id=\"P{}\">", index + 1);
    for (number, measure) in score.measures.iter().enumerate() {
        let _ = writeln!(out, "    <measure number=\"{}\">", number + 1);
        let staves = measure.staves.len();
        if number == 0 {
            let _ = write!(
                out,
                "      <attributes><divisions>{DIVISIONS}</divisions><key><fifths>{}</fifths></key><time><beats>{}</beats><beat-type>{}</beat-type></time>",
                score.fifths, score.signature.beats, score.signature.unit
            );
            if staves > 1 {
                let _ = write!(out, "<staves>{staves}</staves>");
            }
            for (i, staff) in measure.staves.iter().enumerate() {
                let number = if staves > 1 {
                    format!(" number=\"{}\"", i + 1)
                } else {
                    String::new()
                };
                let clef = match staff.clef {
                    Clef::Treble => "<sign>G</sign><line>2</line>",
                    Clef::Bass => "<sign>F</sign><line>4</line>",
                    Clef::Percussion => "<sign>percussion</sign>",
                };
                let _ = write!(out, "<clef{number}>{clef}</clef>");
            }
            out.push_str("</attributes>\n");
        }
        for (i, staff) in measure.staves.iter().enumerate() {
            if i > 0 {
                let _ = writeln!(
                    out,
                    "      <backup><duration>{}</duration></backup>",
                    duration(score.signature.ticks_per_bar())
                );
            }
            for (at, element) in staff.elements.iter().enumerate() {
                let place = Place {
                    element,
                    previous: at.checked_sub(1).and_then(|p| staff.elements.get(p)),
                    next: staff.elements.get(at + 1),
                    clef: staff.clef,
                    voice: i + 1,
                    staves,
                };
                if element.heads.is_empty() {
                    note(out, &place, None);
                } else {
                    for head in element.heads.iter().enumerate() {
                        note(out, &place, Some(head));
                    }
                }
            }
        }
        out.push_str("    </measure>\n");
    }
    out.push_str("  </part>\n");
}

/// The MusicXML document for `parts`, one after another in the order given.
pub fn musicxml(title: &str, parts: &[Part]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE score-partwise PUBLIC \"-//Recordare//DTD MusicXML 4.0 Partwise//EN\" \"http://www.musicxml.org/dtds/partwise.dtd\">\n\
         <score-partwise version=\"4.0\">\n",
    );
    let _ = writeln!(
        out,
        "  <work><work-title>{}</work-title></work>",
        escape(title)
    );
    out.push_str("  <identification><encoding><software>Onda</software></encoding></identification>\n  <part-list>\n");
    for (i, part) in parts.iter().enumerate() {
        let _ = writeln!(
            out,
            "    <score-part id=\"P{}\"><part-name>{}</part-name></score-part>",
            i + 1,
            escape(&part.name)
        );
    }
    out.push_str("  </part-list>\n");
    for (i, each) in parts.iter().enumerate() {
        part(&mut out, i, each);
    }
    out.push_str("</score-partwise>\n");
    out
}

#[cfg(test)]
mod tests {
    use onda_time::TimeSignature;

    use super::*;
    use crate::score::{InputNote, Options, arrange};

    fn balanced(xml: &str) {
        let mut open = Vec::new();
        for tag in xml.split('<').skip(1) {
            let tag = &tag[..tag.find('>').expect("an unclosed tag")];
            if tag.starts_with(['?', '!']) || tag.ends_with('/') {
                continue;
            }
            let name = tag.split_whitespace().next().unwrap();
            match name.strip_prefix('/') {
                Some(name) => assert_eq!(open.pop(), Some(name), "at </{name}>"),
                None => open.push(name),
            }
        }
        assert!(open.is_empty(), "left open: {open:?}");
    }

    #[test]
    fn a_two_hand_part_is_well_formed() {
        let notes = [
            InputNote {
                start: 0,
                length: PPQ * 5,
                pitch: 40,
            },
            InputNote {
                start: 0,
                length: PPQ / 2,
                pitch: 73,
            },
            InputNote {
                start: PPQ / 2,
                length: PPQ / 2,
                pitch: 75,
            },
        ];
        let options = Options {
            signature: TimeSignature { beats: 4, unit: 4 },
            fifths: None,
            percussion: false,
        };
        let parts = [Part {
            name: "Keys <&> \u{1}".into(),
            score: arrange(&notes, 0, options),
        }];
        let xml = musicxml("A \"song\"", &parts);
        balanced(&xml);
        assert!(xml.contains("<work-title>A &quot;song&quot;</work-title>"));
        assert!(xml.contains("<part-name>Keys &lt;&amp;&gt; </part-name>"));
        assert!(xml.contains("<staves>2</staves>"));
        assert!(xml.contains("<backup><duration>48</duration></backup>"));
        assert!(xml.contains("<tie type=\"start\"/>"));
        assert!(xml.contains("<beam number=\"1\">begin</beam>"));
        assert!(xml.contains("<beam number=\"1\">end</beam>"));
    }
}
