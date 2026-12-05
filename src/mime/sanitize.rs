//! Message HTML → a self-contained document for a sandboxed iframe.
//!
//! Defence in depth: ammonia removes scripts, event handlers and dangerous URLs here, and
//! the UI renders the result in `<iframe sandbox>` without `allow-scripts`. Remote resources
//! (images, CSS `url()`) are stripped unless the user asked for them, so opening a message
//! does not tell a tracker anything.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// On a phone-width frame, fixed-width (600px) newsletter tables shrink to fit instead of
/// being cut off at the right edge; `min-width` is dropped too, since a cell with
/// `min-width:394px` (Instagram) otherwise widens every table around it, and so do a cell's
/// `width` attribute (a minimum in table layout) and `white-space:nowrap` text.
/// `break-word`, not `anywhere`: `anywhere` also shrinks min-content widths, which collapses
/// table-based newsletter layouts into narrow columns with words broken mid-letter.
const FRAME_STYLE: &str = "html{margin:0;padding:0}body{margin:0;padding:12px;\
font:14px/1.5 system-ui,sans-serif;color:#1f2328;background:#fff;overflow-wrap:break-word}\
img{max-width:100%;height:auto}pre{white-space:pre-wrap}\
blockquote{margin:0 0 0 .5em;padding-left:.75em;border-left:3px solid #d0d7de}\
details.wm-q>summary{display:inline-block;margin:6px 0;padding:0 9px;border:1px solid #d0d7de;\
border-radius:10px;background:#f6f8fa;color:#57606a;font:12px/20px system-ui,sans-serif;\
cursor:pointer;list-style:none}details.wm-q>summary::-webkit-details-marker{display:none}\
details.wm-q[open]>summary .s,details.wm-q:not([open])>summary .h{display:none}\
@media (max-width:640px){body{padding:8px}table{width:100%!important;max-width:100%!important}\
td,th{height:auto!important}td[width],th[width]{width:auto!important}\
[style*=nowrap]{white-space:normal!important}img{height:auto!important}*{min-width:0!important}}";

/// Returns the full HTML document and whether any remote resource was removed.
pub fn document(html: &str, cids: &HashMap<String, String>, allow_remote: bool) -> (String, bool) {
    let (body, blocked) = body(html, cids, allow_remote);
    let body = collapse_quotes(&body);
    // A blocked image keeps its <img> without a src: browsers draw a broken-image icon and
    // its alt text (often underlined, inside a link) where the picture would be. Leave them
    // out until the user shows images; the notice above the message says they are hidden.
    // A picture drawn as a CSS background (Instagram's photo grid) leaves its sized box
    // behind as blank space: a box whose style lost a url() and holds nothing but blocked
    // images (a tile's small badge) shrinks to its text: nothing for a photo tile, the
    // words for a banner.
    let head = if blocked {
        concat!(
            "<style>img:not([src]){display:none!important}",
            "[style*=\"/*remote*/\"]:not(:has(:not(img:not([src])))){width:auto!important;height:auto!important;",
            "min-width:0!important;min-height:0!important;padding:0!important;margin:0!important}",
            "</style>"
        )
    } else {
        ""
    };
    (wrap(&body, head), blocked)
}

/// The sanitized body fragment, and whether any remote resource was removed.
pub fn body(html: &str, cids: &HashMap<String, String>, allow_remote: bool) -> (String, bool) {
    let blocked = Arc::new(AtomicBool::new(false));
    let body = clean(html, cids, allow_remote, blocked.clone());
    let (body, css_blocked) = neutralize_style_blocks(&body, allow_remote);
    (body, blocked.load(Ordering::Relaxed) || css_blocked)
}

/// Long quoted text (a top-level `<blockquote>`, usually the rest of the thread) starts
/// folded behind "Show quoted text", as Roundcube's hide_blockquote does for plain text.
/// `<details>` opens without any script, so it works in the sandboxed frame. Runs on
/// sanitized markup, where every attribute value is quoted.
pub fn collapse_quotes(html: &str) -> String {
    const SUMMARY: &str = "<details class=\"wm-q\"><summary><span class=\"s\">••• Show quoted text</span>\
        <span class=\"h\">Hide quoted text</span></summary>";
    let b = html.as_bytes();
    // (start of the opening tag, end after the closing tag) of each long top-level quote.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let (mut depth, mut start, mut text, mut breaks) = (0usize, 0usize, 0usize, 0usize);
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            if depth > 0 && !b[i].is_ascii_whitespace() {
                text += 1;
            }
            i += 1;
            continue;
        }
        // A tag: up to the '>' that isn't inside a quoted attribute value.
        let tag_start = i;
        let mut quote = None;
        while i < b.len() {
            match (quote, b[i]) {
                (None, b'"' | b'\'') => quote = Some(b[i]),
                (Some(q), c) if c == q => quote = None,
                (None, b'>') => break,
                _ => {}
            }
            i += 1;
        }
        i += 1;
        let tag = &html[tag_start..i.min(html.len())];
        let name: String = tag[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect::<String>()
            .to_ascii_lowercase();
        match name.as_str() {
            "blockquote" => {
                if depth == 0 {
                    (start, text, breaks) = (tag_start, 0, 0);
                }
                depth += 1;
            }
            "/blockquote" if depth > 0 => {
                depth -= 1;
                if depth == 0 && (breaks >= 4 || text >= 300) {
                    spans.push((start, i.min(html.len())));
                }
            }
            "br" | "p" | "div" | "li" | "tr" if depth > 0 => breaks += 1,
            _ => {}
        }
    }
    let mut out = String::with_capacity(html.len() + spans.len() * 200);
    let mut last = 0;
    for (s, e) in spans {
        out.push_str(&html[last..s]);
        out.push_str(SUMMARY);
        out.push_str(&html[s..e]);
        out.push_str("</details>");
        last = e;
    }
    out.push_str(&html[last..]);
    out
}

/// A standalone document around an already-sanitized body; `head` is trusted extra markup.
pub fn wrap(body: &str, head: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><base target=\"_blank\">\
         <style>{FRAME_STYLE}</style>{head}</head><body>{body}</body></html>"
    )
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn is_remote(url: &str) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    u.starts_with("http:") || u.starts_with("https:") || u.starts_with("//")
}

/// A remote URL the user allowed, as the frame may load it. The frame inherits the app's
/// CSP (`img-src https:`), so a plain `http:` image would stay broken even after "Show
/// images"; ask for the same resource over HTTPS, as browsers' mixed-content upgrade does.
fn allowed_remote(url: &str) -> Cow<'_, str> {
    let t = url.trim();
    match t.get(..5) {
        Some(p) if p.eq_ignore_ascii_case("http:") => Cow::Owned(format!("https:{}", &t[5..])),
        _ => Cow::Borrowed(url),
    }
}

/// The value of a legacy colour attribute (`bgcolor`, `text`), if it is a plain colour.
fn plain_color(v: &str) -> Option<&str> {
    let v = v.trim();
    (!v.is_empty() && v.len() <= 32 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '#'))
        .then_some(v)
}

/// Attributes of a start tag (`rest` begins right after the tag name), lowercased names.
fn tag_attributes(rest: &str) -> (Vec<(String, String)>, usize) {
    let b = rest.as_bytes();
    let mut attrs = Vec::new();
    let mut i = 0;
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() || b[i] == b'>' {
            return (attrs, (i + 1).min(b.len()));
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let name = rest[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                let vs = i + 1;
                i = vs;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                value = rest[vs..i].to_owned();
                i = (i + 1).min(b.len());
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                value = rest[vs..i].to_owned();
            }
        }
        attrs.push((name, value));
    }
}

/// A fragment sanitizer drops `<body>` and with it the message's page colours: a newsletter
/// with white text on a dark body would render white on white. Turn the body into a
/// wrapper `<div>` whose style carries them (the result is sanitized like any style).
fn lift_body(html: &str) -> Cow<'_, str> {
    let lower = html.to_ascii_lowercase();
    let Some(open) = lower.match_indices("<body").map(|(i, _)| i).find(|&i| {
        lower[i + 5..]
            .bytes()
            .next()
            .is_none_or(|c| c.is_ascii_whitespace() || c == b'>' || c == b'/')
    }) else {
        return Cow::Borrowed(html);
    };
    let (attrs, len) = tag_attributes(&html[open + 5..]);
    let mut style = String::new();
    let mut background = None;
    for (name, value) in &attrs {
        match name.as_str() {
            "bgcolor" => {
                if let Some(c) = plain_color(value) {
                    style.push_str(&format!("background-color:{c};"));
                }
            }
            "text" => {
                if let Some(c) = plain_color(value) {
                    style.push_str(&format!("color:{c};"));
                }
            }
            // As a style, so the CSS rules for remote content (blocking, https) apply.
            "background" if !value.contains(['"', '\'', '(', ')', '\\']) => {
                background = Some(value.trim().to_owned())
            }
            _ => {}
        }
    }
    if let Some(bg) = background {
        style.push_str(&format!("background-image:url('{bg}');"));
    }
    if let Some((_, s)) = attrs.iter().find(|(n, _)| n == "style") {
        style.push_str(s);
    }
    let mut tag = String::from("<div");
    if !style.is_empty() {
        tag.push_str(&format!(" style=\"{}\"", escape(&style)));
    }
    tag.push('>');
    let after = &html[open + 5 + len..];
    let after_lower = &lower[open + 5 + len..];
    let body = match after_lower.rfind("</body") {
        Some(c) => {
            let end = after_lower[c..]
                .find('>')
                .map_or(after.len(), |e| c + e + 1);
            format!("{}</div>{}", &after[..c], &after[end..])
        }
        None => format!("{after}</div>"),
    };
    Cow::Owned(format!("{}{tag}{body}", &html[..open]))
}

fn clean(
    html: &str,
    cids: &HashMap<String, String>,
    allow_remote: bool,
    blocked: Arc<AtomicBool>,
) -> String {
    let cids = cids.clone();
    let html = lift_body(html);
    let mut b = ammonia::Builder::default();
    b.rm_clean_content_tags(&["style"])
        // A <title> in the message's <head> would otherwise show up as text above the mail.
        .add_clean_content_tags(&["title"])
        .add_tags(&["style", "center", "font"])
        .add_generic_attributes(&[
            "style",
            "class",
            "align",
            "valign",
            "bgcolor",
            "width",
            "height",
            "border",
            "cellpadding",
            "cellspacing",
            "color",
            "dir",
        ])
        .add_tag_attributes("font", &["face", "size", "color"])
        .add_tag_attributes("table", &["background"])
        .add_tag_attributes("td", &["background"])
        .add_tag_attributes("th", &["background"])
        .add_tag_attributes("tr", &["background"])
        .url_schemes(HashSet::from(["http", "https", "mailto", "data", "cid"]))
        .link_rel(Some("noopener noreferrer"))
        .set_tag_attribute_value("a", "target", "_blank")
        .attribute_filter(
            move |element, attribute, value| match (element, attribute) {
                ("img", "src") => {
                    let v = value.trim();
                    if let Some(cid) = v.strip_prefix("cid:") {
                        return cids.get(cid).map(|d| Cow::Owned(d.clone()));
                    }
                    if v.to_ascii_lowercase().starts_with("data:image/") {
                        return Some(Cow::Borrowed(value));
                    }
                    if is_remote(v) {
                        if allow_remote {
                            return Some(allowed_remote(value));
                        }
                        blocked.store(true, Ordering::Relaxed);
                    }
                    None
                }
                // Legacy background images on tables and cells.
                (_, "background") => {
                    let v = value.trim();
                    if v.to_ascii_lowercase().starts_with("data:image/") {
                        return Some(Cow::Borrowed(value));
                    }
                    if is_remote(v) {
                        if allow_remote {
                            return Some(allowed_remote(value));
                        }
                        blocked.store(true, Ordering::Relaxed);
                    }
                    None
                }
                ("a", "href") => {
                    let v = value.trim().to_ascii_lowercase();
                    (v.starts_with("http:") || v.starts_with("https:") || v.starts_with("mailto:"))
                        .then_some(Cow::Borrowed(value))
                }
                // With images blocked, an image's own `display:…!important` would beat the
                // frame's rule that hides blocked images (inline !important wins).
                ("img", "style") if !allow_remote => {
                    let (css, hit) = neutralize_css(&strip_important(value), false);
                    if hit {
                        blocked.store(true, Ordering::Relaxed);
                    }
                    Some(Cow::Owned(css))
                }
                (_, "style") => {
                    let (css, hit) = neutralize_css(value, allow_remote);
                    if hit {
                        blocked.store(true, Ordering::Relaxed);
                    }
                    Some(Cow::Owned(css))
                }
                _ => Some(Cow::Borrowed(value)),
            },
        );
    b.clean(&html).to_string()
}

/// `css` without any `!important` (also written `! important`).
fn strip_important(css: &str) -> String {
    let lower = css.to_ascii_lowercase();
    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    while i < css.len() {
        if lower[i..].starts_with('!') {
            let rest = lower[i + 1..].trim_start();
            if rest.starts_with("important") {
                i = css.len() - rest.len() + "important".len();
                continue;
            }
        }
        let ch = css[i..].chars().next().expect("in bounds");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Strips `@import` always, and `url(...)` pointing anywhere but `data:` unless remote
/// content is allowed. Returns whether anything remote was removed.
/// What a blocked `url(...)` becomes: no image, plus a comment `document` can select on.
const BLOCKED_URL: &str = "none/*remote*/";

pub fn neutralize_css(css: &str, allow_remote: bool) -> (String, bool) {
    let mut out = String::with_capacity(css.len());
    let mut hit = false;
    let lower = css.to_ascii_lowercase();
    let mut i = 0;
    while i < css.len() {
        let rest = &lower[i..];
        if rest.starts_with("@import") {
            hit = true;
            i += "@import".len();
            out.push_str("/* */");
            continue;
        }
        if rest.starts_with("expression(") || rest.starts_with("behavior:") {
            i += 1;
            out.push('_');
            continue;
        }
        if rest.starts_with("url(") {
            let close = rest.find(')').map_or(css.len(), |c| i + c + 1);
            let inner = lower[i + 4..close.saturating_sub(1).max(i + 4)]
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .trim();
            if inner.starts_with("data:") {
                out.push_str(&css[i..close]);
            } else if allow_remote {
                // Same upgrade as for <img>: the frame's CSP only lets https: images load.
                let seg = &css[i..close];
                match seg.to_ascii_lowercase().find("http:") {
                    Some(h) if inner.starts_with("http:") => {
                        out.push_str(&seg[..h]);
                        out.push_str("https:");
                        out.push_str(&seg[h + 5..]);
                    }
                    _ => out.push_str(seg),
                }
            } else {
                hit = true;
                // The marker lets `document` collapse boxes that only held this picture.
                out.push_str(BLOCKED_URL);
            }
            i = close;
            continue;
        }
        let ch = css[i..].chars().next().expect("in bounds");
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, hit)
}

fn neutralize_style_blocks(html: &str, allow_remote: bool) -> (String, bool) {
    let mut out = String::with_capacity(html.len());
    let mut hit = false;
    let mut rest = html;
    while let Some(start) = rest.find("<style") {
        let Some(open_end) = rest[start..].find('>').map(|e| start + e + 1) else {
            break;
        };
        let close = rest[open_end..]
            .find("</style>")
            .map_or(rest.len(), |c| open_end + c);
        out.push_str(&rest[..open_end]);
        let (css, h) = neutralize_css(&rest[open_end..close], allow_remote);
        hit |= h;
        out.push_str(&css);
        rest = &rest[close..];
        if rest.is_empty() {
            break;
        }
        out.push_str("</style>");
        rest = &rest["</style>".len()..];
    }
    out.push_str(rest);
    (out, hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(html: &str) -> (String, bool) {
        document(html, &HashMap::new(), false)
    }

    #[test]
    fn full_documents_keep_page_colours_and_drop_the_title() {
        let (d, _) = doc(
            r##"<html><head><title>Weekly digest</title><style>.a{color:red}</style></head>
               <BODY bgcolor="#111111" text=white style="padding:0"><p class="a">hi</p></body></html>"##,
        );
        assert!(!d.contains("Weekly digest"), "{d}");
        assert!(d.contains(".a{color:red}"), "{d}");
        assert!(
            d.contains(r#"<div style="background-color:#111111;color:white;padding:0"><p class="a">hi</p></div>"#),
            "{d}"
        );
        // A hostile body attribute can't break out of the generated style.
        let (d, _) = doc(r#"<body bgcolor='red" onload="x' style="color:red"><p>x</p></body>"#);
        assert!(!d.contains("onload"), "{d}");
    }

    #[test]
    fn body_background_follows_remote_rules() {
        let html = r#"<body background="http://t.example/bg.png"><p>x</p></body>"#;
        let (d, blocked) = doc(html);
        assert!(blocked && !d.contains("t.example"), "{d}");
        let (d, _) = document(html, &HashMap::new(), true);
        assert!(d.contains("https://t.example/bg.png"), "{d}");
    }

    #[test]
    fn allowed_http_images_load_over_https() {
        let (d, _) = document(
            r#"<img src="http://t.example/p.png"><table background="HTTP://t.example/t.png"><tr><td style="background:url(http://t.example/c.png)">x</td></tr></table>"#,
            &HashMap::new(),
            true,
        );
        assert!(d.contains(r#"src="https://t.example/p.png""#), "{d}");
        assert!(d.contains(r#"background="https://t.example/t.png""#), "{d}");
        assert!(d.contains("url(https://t.example/c.png)"), "{d}");
        assert!(!d.contains("http://"), "{d}");
        let (d, blocked) =
            doc(r#"<table background="https://t/x.png"><tr><td>x</td></tr></table>"#);
        assert!(blocked && !d.contains("https://t/"), "{d}");
    }

    #[test]
    fn long_quotes_fold_short_ones_stay() {
        let long = "<p>Yes.</p><blockquote><p>a</p><p>b</p><blockquote><p>c</p></blockquote><p>d</p></blockquote><p>tail</p>".to_string();
        let out = collapse_quotes(&long);
        assert_eq!(out.matches("<details").count(), 1, "{out}");
        assert!(out.starts_with("<p>Yes.</p><details class=\"wm-q\">"));
        assert!(out.ends_with("</blockquote></details><p>tail</p>"));
        let short = "<blockquote>ok</blockquote>";
        assert_eq!(collapse_quotes(short), short);
        // A '<blockquote' inside an attribute value is not a tag.
        let tricky = "<a title=\"<blockquote>\">x</a><p>y</p>";
        assert_eq!(collapse_quotes(tricky), tricky);
        // End to end, through the sanitizer.
        let (doc, _) = document(&long, &HashMap::new(), false);
        assert!(doc.contains("<details class=\"wm-q\"><summary>"));
    }

    #[test]
    fn strips_active_content() {
        let (d, _) = doc(
            r#"<script>alert(1)</script><img src=x onerror="alert(1)"><a href="javascript:alert(1)">x</a>
               <iframe src="https://evil"></iframe><form action="https://evil"><input></form>
               <svg><script>alert(1)</script></svg><object data="x"></object>"#,
        );
        for bad in [
            "<script",
            "onerror",
            "javascript:",
            "<iframe",
            "<form",
            "<input",
            "<object",
            "alert(1)",
        ] {
            assert!(!d.contains(bad), "{bad} survived: {d}");
        }
    }

    #[test]
    fn keeps_layout_and_safe_links() {
        let (d, _) = doc(
            r##"<table width="100%" bgcolor="#eee"><tr><td align="center"><a href="https://ok.example">ok</a></td></tr></table>"##,
        );
        assert!(d.contains(r#"href="https://ok.example""#));
        assert!(d.contains(r#"target="_blank""#));
        assert!(d.contains("noopener"));
        assert!(d.contains(r##"bgcolor="#eee""##));
    }

    #[test]
    fn blocks_remote_css_and_images() {
        let (d, blocked) = doc(
            r#"<style>@import url(https://t/x.css); .a{background:url('https://t/bg.png')} .b{background:url(data:image/png;base64,AA==)}</style>
               <div style="background-image: url(https://t/p.gif)">x</div><img src="https://t/p.gif">"#,
        );
        assert!(blocked);
        assert!(!d.contains("https://t/"), "{d}");
        assert!(d.contains("data:image/png;base64,AA=="));
    }

    #[test]
    fn blocked_images_take_no_space() {
        let (d, blocked) = doc(r#"<img src="https://t/p.gif" alt="Hero" width="560">"#);
        assert!(blocked);
        assert!(d.contains("img:not([src]){display:none"), "{d}");
        let (d, _) = document(r#"<img src="https://t/p.gif">"#, &HashMap::new(), true);
        assert!(!d.contains("img:not([src])"), "{d}");
        // PostHog: an inline !important display would win over the hiding rule.
        let (d, _) = doc(
            r#"<img src="https://t/p.gif" style="display: inline-block !important;width:30%">"#,
        );
        assert!(!d.contains("important\""), "{d}");
        assert!(d.contains("display: inline-block ;width:30%"), "{d}");
        assert_eq!(strip_important("a:b ! IMPORTANT;c:d!important"), "a:b ;c:d");
        // Instagram: photo tiles are sized divs with a background picture and no content.
        let (d, _) = doc(
            r#"<a href="https://i/p"><div style="background:url(https://t/p.jpg) center / cover; width:130px; height:162px"> <img src="https://t/badge.png" width="18"></div></a>"#,
        );
        assert!(!d.contains("https://t/"), "{d}");
        assert!(d.contains("background:none/*remote*/ center"), "{d}");
        assert!(
            d.contains(r#"[style*="/*remote*/"]:not(:has(:not(img:not([src])))){width:auto"#),
            "{d}"
        );
    }

    #[test]
    fn allows_remote_when_asked() {
        let (d, blocked) = document(r#"<img src="https://t/p.gif">"#, &HashMap::new(), true);
        assert!(!blocked);
        assert!(d.contains("https://t/p.gif"));
    }

    #[test]
    fn css_scanner_handles_unicode_and_unclosed() {
        assert_eq!(
            neutralize_css("a{content:'é'} url(https://x", false).0,
            "a{content:'é'} none/*remote*/"
        );
        assert_eq!(
            neutralize_css("color:red", false),
            ("color:red".to_owned(), false)
        );
    }
}
