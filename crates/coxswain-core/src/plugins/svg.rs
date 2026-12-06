//! A plugin's SVG picture drawn into a PNG here (#1199), so no SVG text a plugin wrote reaches
//! a web view or a terminal: both apps get pixels. Nothing outside the picture is loaded (no
//! files, no addresses, no embedded pictures; text is not drawn: this build of usvg has no
//! fonts), and its size is bounded before it is drawn: its elements counted with every `<use>`
//! expanded, its sides and pixels against the contract's caps, then scaled to fit `SIDE`.

use super::limits::{MAX_PICTURE_PIXELS, MAX_PICTURE_SIDE};
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;

/// Elements a picture may have once every `<use>` is expanded.
const MAX_NODES: usize = 100_000;
/// The longest side a picture is drawn at for a preview.
pub const SIDE: u32 = 2048;

/// The elements `doc` has once every `<use>` is expanded, stopping past `MAX_NODES`; none when
/// a `<use>` leads back to itself.
fn expanded(doc: &usvg::roxmltree::Document) -> Option<usize> {
    let ids: HashMap<&str, usvg::roxmltree::Node> = doc.descendants().filter_map(|n| n.attribute("id").map(|id| (id, n))).collect();
    let mut memo: HashMap<usvg::roxmltree::NodeId, usize> = HashMap::new();
    fn count<'a>(n: usvg::roxmltree::Node<'a, 'a>, ids: &HashMap<&str, usvg::roxmltree::Node<'a, 'a>>, memo: &mut HashMap<usvg::roxmltree::NodeId, usize>, path: &mut Vec<usvg::roxmltree::NodeId>) -> Option<usize> {
        if let Some(&c) = memo.get(&n.id()) {
            return Some(c);
        }
        if path.contains(&n.id()) {
            return None;
        }
        path.push(n.id());
        let mut total = 1usize;
        for c in n.children().filter(|c| c.is_element()) {
            total = total.saturating_add(count(c, ids, memo, path)?);
        }
        if n.tag_name().name() == "use" {
            let href = n.attributes().find(|a| a.name() == "href").map(|a| a.value()).unwrap_or("");
            if let Some(target) = href.strip_prefix('#').and_then(|id| ids.get(id)) {
                total = total.saturating_add(count(*target, ids, memo, path)?);
            }
        }
        path.pop();
        let total = total.min(MAX_NODES + 1);
        memo.insert(n.id(), total);
        Some(total)
    }
    count(doc.root_element(), &ids, &mut memo, &mut Vec::new())
}

/// The elements of a parsed picture, as drawn.
fn nodes(g: &usvg::Group) -> usize {
    g.children().iter().map(|n| match n {
        usvg::Node::Group(g) => 1 + nodes(g),
        _ => 1,
    }).sum()
}

/// The SVG `data` drawn as a PNG at most `SIDE` pixels a side, or why it is not drawn.
pub fn png(data: &[u8]) -> Result<Vec<u8>, String> {
    let text = std::str::from_utf8(data).map_err(|_| "not UTF-8".to_string())?;
    let doc = usvg::roxmltree::Document::parse_with_options(text, usvg::roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() }).map_err(|e| e.to_string())?;
    match expanded(&doc) {
        None => return Err("a <use> that leads back to itself".into()),
        Some(n) if n > MAX_NODES => return Err(format!("more than {MAX_NODES} elements once every <use> is expanded")),
        _ => {}
    }
    let opt = usvg::Options {
        resources_dir: None,
        // No picture inside it is loaded: not from a file, an address or a data: URL.
        image_href_resolver: usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) },
        max_depth: 64,
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(data, &opt).map_err(|e| e.to_string())?;
    if nodes(tree.root()) > MAX_NODES {
        return Err(format!("more than {MAX_NODES} elements"));
    }
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if !(w >= 1.0 && h >= 1.0) || w > MAX_PICTURE_SIDE as f32 || h > MAX_PICTURE_SIDE as f32 || (w as f64) * (h as f64) > MAX_PICTURE_PIXELS as f64 {
        return Err(format!("{w} by {h}, at most {MAX_PICTURE_SIDE} a side and 64 megapixels"));
    }
    let scale = (SIDE as f32 / w.max(h)).min(1.0);
    let (pw, ph) = (((w * scale).ceil() as u32).max(1), ((h * scale).ceil() as u32).max(1));
    let mut pixmap = tiny_skia::Pixmap::new(pw, ph).ok_or("no room to draw it")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap.encode_png().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(svg: &str) -> Result<Vec<u8>, String> {
        png(svg.as_bytes())
    }

    #[test]
    fn a_picture_is_drawn_and_nothing_outside_it_is_reached() {
        let ok = drawn(r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>"#).unwrap();
        assert!(ok.starts_with(b"\x89PNG"));
        // Scripts, handlers, links, outside pictures and styles: drawn without them, nothing run
        // or fetched (there is nothing here that could run or fetch).
        for svg in [
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" onload="alert(1)"><script>alert(2)</script><rect width="5" height="5"/></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image xlink:href="http://example.invalid/p.png" width="5" height="5"/><image href="file:///etc/passwd" width="5" height="5"/></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@import url(http://example.invalid/x.css); rect { fill: url(http://example.invalid/f) }</style><rect width="5" height="5" style="fill:\75 rl(http://example.invalid)"/></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg" xml:base="http://example.invalid/" width="10" height="10"><foreignObject width="5" height="5"><div xmlns="http://www.w3.org/1999/xhtml">x</div></foreignObject></svg>"#,
        ] {
            assert!(drawn(svg).is_ok_and(|p| p.starts_with(b"\x89PNG")), "{svg}");
        }
        // A document type (entities) is refused.
        assert!(drawn(r#"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY a "aaaa">]><svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><text>&a;</text></svg>"#).is_err());
    }

    #[test]
    fn a_use_bomb_a_loop_and_a_huge_picture_are_refused() {
        let mut bomb = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><rect id="l0" width="1" height="1"/>"#);
        for i in 1..12 {
            bomb.push_str(&format!(r##"<g id="l{i}">{}</g>"##, format!(r##"<use href="#l{}"/>"##, i - 1).repeat(10)));
        }
        bomb.push_str(r##"</defs><use href="#l11"/></svg>"##);
        assert!(drawn(&bomb).unwrap_err().contains("elements"), "a <use> bomb");
        let looped = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><g id="a"><use href="#b"/></g><g id="b"><use href="#a"/></g></svg>"##;
        assert!(drawn(looped).is_err());
        assert!(drawn(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100000" height="100000"/>"#).is_err());
        assert!(drawn(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1e30 1e30"/>"#).is_err());
        // Large but allowed: drawn at SIDE at most.
        let big = drawn(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8000" height="4000"><rect width="8000" height="4000"/></svg>"#).unwrap();
        let w = u32::from_be_bytes(big[16..20].try_into().unwrap());
        assert_eq!(w, SIDE);
    }
}
