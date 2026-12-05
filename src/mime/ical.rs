//! Calendar invitations in mail (iMIP, RFC 6047): reading the event out of a text/calendar
//! part, and writing the REPLY that answers it. Only the first VEVENT is used; recurring
//! series, time-zone definitions and alarms are not interpreted.

use crate::types::{Address, Attendee, Invite, InviteReply};

/// One content line: name, parameters (upper-cased names) and the raw value.
#[derive(Debug, Clone)]
struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
    /// The unfolded line as it was, for copying into a reply.
    raw: String,
}

impl Line {
    fn param(&self, p: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(p))
            .map(|(_, v)| v.as_str())
    }
}

fn unfold(src: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in src.replace("\r\n", "\n").split('\n') {
        if let Some(rest) = l.strip_prefix([' ', '\t'])
            && let Some(last) = out.last_mut()
        {
            last.push_str(rest);
        } else if !l.is_empty() {
            out.push(l.to_owned());
        }
    }
    out
}

fn parse_line(raw: &str) -> Option<Line> {
    // The value starts at the first ':' outside a quoted parameter value.
    let mut quoted = false;
    let mut colon = None;
    for (i, c) in raw.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let (head, value) = (&raw[..colon], &raw[colon + 1..]);
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in head.chars() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    let name = parts.remove(0).to_ascii_uppercase();
    let params = parts
        .into_iter()
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.to_ascii_uppercase(), v.to_owned()))
        })
        .collect();
    Some(Line {
        name,
        params,
        value: value.to_owned(),
        raw: raw.to_owned(),
    })
}

fn unescape(v: &str) -> String {
    let mut out = String::new();
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn mailto(v: &str) -> String {
    let v = v.trim();
    v.get(..7)
        .filter(|p| p.eq_ignore_ascii_case("mailto:"))
        .map_or(v, |_| &v[7..])
        .to_owned()
}

/// (value for `Invite`, all-day, tz) from a DTSTART/DTEND line.
fn when(l: &Line) -> Option<(String, bool, Option<String>)> {
    let v = l.value.trim();
    let d = |s: &str| -> Option<String> {
        (s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| format!("{}-{}-{}", &s[..4], &s[4..6], &s[6..8]))
    };
    if l.param("VALUE")
        .is_some_and(|x| x.eq_ignore_ascii_case("DATE"))
        || v.len() == 8
    {
        return Some((d(v)?, true, None));
    }
    let (date, time) = v.split_once('T')?;
    let utc = time.ends_with('Z');
    let t = time.trim_end_matches('Z');
    if t.len() != 6 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let base = format!("{}T{}:{}:{}", d(date)?, &t[..2], &t[2..4], &t[4..6]);
    Some(if utc {
        (format!("{base}Z"), false, None)
    } else {
        (
            base,
            false,
            l.param("TZID").map(|z| z.trim_matches('"').to_owned()),
        )
    })
}

/// A parsed invitation and the event lines a reply copies.
pub struct Parsed {
    pub invite: Invite,
    event: Vec<Line>,
}

pub fn parse(src: &str) -> Option<Parsed> {
    let mut method = String::new();
    let mut event: Vec<Line> = Vec::new();
    let mut depth = 0; // nesting inside the first VEVENT (VALARM…)
    let mut in_event = false;
    let mut seen_event = false;
    for raw in unfold(src) {
        let Some(l) = parse_line(&raw) else { continue };
        match (
            l.name.as_str(),
            l.value.trim().to_ascii_uppercase().as_str(),
        ) {
            ("BEGIN", "VEVENT") if !seen_event && !in_event => {
                in_event = true;
                seen_event = true;
                continue;
            }
            ("END", "VEVENT") if in_event && depth == 0 => {
                in_event = false;
                continue;
            }
            ("BEGIN", _) if in_event => depth += 1,
            ("END", _) if in_event => depth -= 1,
            ("METHOD", m) if !in_event => method = m.to_owned(),
            _ => {}
        }
        if in_event && depth == 0 && l.name != "BEGIN" && l.name != "END" {
            event.push(l);
        }
    }
    if !seen_event {
        return None;
    }
    let get = |n: &str| event.iter().find(|l| l.name == n);
    let text = |n: &str| {
        get(n)
            .map(|l| unescape(&l.value).trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    let start = get("DTSTART").and_then(when);
    let end = get("DTEND").and_then(when);
    let organizer = get("ORGANIZER").map(|l| Address {
        name: l.param("CN").map(|c| c.trim_matches('"').to_owned()),
        email: mailto(&l.value),
    });
    let attendees = event
        .iter()
        .filter(|l| l.name == "ATTENDEE")
        .map(|l| Attendee {
            name: l.param("CN").map(|c| c.trim_matches('"').to_owned()),
            email: mailto(&l.value),
            status: l
                .param("PARTSTAT")
                .unwrap_or("NEEDS-ACTION")
                .to_ascii_uppercase(),
        })
        .collect();
    let cancelled = method == "CANCEL"
        || get("STATUS").is_some_and(|l| l.value.trim().eq_ignore_ascii_case("CANCELLED"));
    Some(Parsed {
        invite: Invite {
            method: if method.is_empty() {
                "PUBLISH".into()
            } else {
                method
            },
            summary: text("SUMMARY").unwrap_or_else(|| "(no title)".into()),
            location: text("LOCATION"),
            description: text("DESCRIPTION"),
            all_day: start.as_ref().is_some_and(|s| s.1),
            tz: start.as_ref().and_then(|s| s.2.clone()),
            start: start.map(|s| s.0),
            end: end.map(|e| e.0),
            organizer,
            attendees,
            cancelled,
        },
        event,
    })
}

fn escape(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
}

/// RFC 5545 §3.1: lines longer than 75 octets are folded (on character boundaries).
fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut len = 0;
    for c in line.chars() {
        if len + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            len = 1;
        }
        out.push(c);
        len += c.len_utf8();
    }
    out.push_str("\r\n");
    out
}

pub fn partstat(r: InviteReply) -> &'static str {
    match r {
        InviteReply::Accepted => "ACCEPTED",
        InviteReply::Tentative => "TENTATIVE",
        InviteReply::Declined => "DECLINED",
    }
}

/// The METHOD:REPLY calendar for `me` answering `p` with `r`.
pub fn reply(p: &Parsed, me: &Address, r: InviteReply, prodid: &str, now: &str) -> String {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_owned(),
        format!("PRODID:-//{}//EN", escape(prodid)),
        "VERSION:2.0".into(),
        "METHOD:REPLY".into(),
        "BEGIN:VEVENT".into(),
    ];
    // What identifies the event (and its instance) for the organizer's calendar.
    for name in [
        "UID",
        "RECURRENCE-ID",
        "SEQUENCE",
        "ORGANIZER",
        "DTSTART",
        "DTEND",
        "SUMMARY",
    ] {
        if let Some(l) = p.event.iter().find(|l| l.name == name) {
            lines.push(l.raw.clone());
        }
    }
    lines.push(format!("DTSTAMP:{now}"));
    let cn = me
        .name
        .as_deref()
        .filter(|n| !n.is_empty())
        .map(|n| format!(";CN=\"{}\"", n.replace('"', "")))
        .unwrap_or_default();
    lines.push(format!(
        "ATTENDEE;PARTSTAT={}{cn}:mailto:{}",
        partstat(r),
        me.email
    ));
    lines.push("END:VEVENT".into());
    lines.push("END:VCALENDAR".into());
    lines.iter().map(|l| fold(l)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INVITE: &str = "BEGIN:VCALENDAR\r\nPRODID:-//Test//EN\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VTIMEZONE\r\nTZID:Asia/Ulaanbaatar\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0800\r\nTZOFFSETTO:+0800\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:abc-123\r\nSEQUENCE:2\r\nDTSTAMP:20261205T060000Z\r\nDTSTART;TZID=Asia/Ulaanbaatar:20261210T100000\r\nDTEND;TZID=Asia/Ulaanbaatar:20261210T110000\r\nSUMMARY:Project kick\r\n off\r\nLOCATION:Room 3\\, floor 2\r\nDESCRIPTION:Agenda:\\nscope\\; owners\r\nORGANIZER;CN=\"Bat: PM\":mailto:bat@example.test\r\nATTENDEE;CN=Me;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:MAILTO:me@example.test\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:sara@example.test\r\nBEGIN:VALARM\r\nTRIGGER:-PT15M\r\nACTION:DISPLAY\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn reads_an_invitation() {
        let p = parse(INVITE).unwrap();
        let i = &p.invite;
        assert_eq!(i.method, "REQUEST");
        assert_eq!(i.summary, "Project kickoff");
        assert_eq!(i.location.as_deref(), Some("Room 3, floor 2"));
        assert_eq!(i.description.as_deref(), Some("Agenda:\nscope; owners"));
        assert_eq!(i.start.as_deref(), Some("2026-12-10T10:00:00"));
        assert_eq!(i.end.as_deref(), Some("2026-12-10T11:00:00"));
        assert_eq!(i.tz.as_deref(), Some("Asia/Ulaanbaatar"));
        assert!(!i.all_day && !i.cancelled);
        let o = i.organizer.as_ref().unwrap();
        assert_eq!(
            (o.name.as_deref(), o.email.as_str()),
            (Some("Bat: PM"), "bat@example.test")
        );
        assert_eq!(i.attendees.len(), 2);
        assert_eq!(i.attendees[0].email, "me@example.test");
        assert_eq!(i.attendees[1].status, "ACCEPTED");
    }

    #[test]
    fn utc_and_all_day() {
        let p = parse("BEGIN:VCALENDAR\nMETHOD:CANCEL\nBEGIN:VEVENT\nUID:x\nDTSTART:20261210T020000Z\nEND:VEVENT\nEND:VCALENDAR\n").unwrap();
        assert_eq!(p.invite.start.as_deref(), Some("2026-12-10T02:00:00Z"));
        assert!(p.invite.cancelled);
        let p = parse("BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:y\nDTSTART;VALUE=DATE:20261224\nEND:VEVENT\nEND:VCALENDAR\n").unwrap();
        assert_eq!(p.invite.start.as_deref(), Some("2026-12-24"));
        assert!(p.invite.all_day);
        assert_eq!(p.invite.method, "PUBLISH");
        assert!(parse("BEGIN:VCALENDAR\nEND:VCALENDAR\n").is_none());
    }

    #[test]
    fn writes_a_reply() {
        let p = parse(INVITE).unwrap();
        let me = Address {
            name: Some("Me Myself".into()),
            email: "me@example.test".into(),
        };
        let r = reply(
            &p,
            &me,
            InviteReply::Accepted,
            "Webmail",
            "20261205T070000Z",
        );
        assert!(r.contains("METHOD:REPLY\r\n"));
        assert!(r.contains("UID:abc-123\r\n"));
        assert!(r.contains("SEQUENCE:2\r\n"));
        assert!(r.contains("ORGANIZER;CN=\"Bat: PM\":mailto:bat@example.test\r\n"));
        assert!(
            r.contains("ATTENDEE;PARTSTAT=ACCEPTED;CN=\"Me Myself\":mailto:me@example.test\r\n")
        );
        assert!(!r.contains("VALARM") && !r.contains("RSVP"));
        assert!(r.lines().all(|l| l.len() <= 75));
        let back = parse(&r).unwrap();
        assert_eq!(back.invite.method, "REPLY");
        assert_eq!(back.invite.attendees[0].status, "ACCEPTED");
    }
}
