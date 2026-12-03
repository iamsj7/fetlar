//! ElementTree-like helpers over roxmltree nodes (namespaced tags, direct children, descendants).

pub use roxmltree::Node;

#[inline]
pub fn is(n: Node, ns: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(ns)
}

/// Element children (like iterating an ElementTree element).
#[inline]
pub fn kids<'a, 'i>(n: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(|c| c.is_element())
}

/// First direct child with this tag (`el.find(tag)`).
#[inline]
pub fn child<'a, 'i>(n: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is(*c, ns, name))
}

/// Direct children with this tag (`el.findall(tag)`).
#[inline]
pub fn children<'a, 'i: 'a>(
    n: Node<'a, 'i>,
    ns: &'a str,
    name: &'a str,
) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    n.children().filter(move |c| is(*c, ns, name))
}

/// A path of direct children (`el.find("a/b/c")`).
pub fn path<'a, 'i>(n: Node<'a, 'i>, steps: &[(&str, &str)]) -> Option<Node<'a, 'i>> {
    let mut cur = n;
    for (ns, name) in steps {
        cur = child(cur, ns, name)?;
    }
    Some(cur)
}

/// The element and its descendants with this tag, in document order (`el.iter(tag)`).
#[inline]
pub fn iter<'a, 'i: 'a>(
    n: Node<'a, 'i>,
    ns: &'a str,
    name: &'a str,
) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    n.descendants().filter(move |c| is(*c, ns, name))
}

/// First descendant with this tag, not the element itself (`el.find(".//tag")`).
#[inline]
pub fn find_desc<'a, 'i: 'a>(n: Node<'a, 'i>, ns: &'a str, name: &'a str) -> Option<Node<'a, 'i>> {
    n.descendants().skip(1).find(|c| is(*c, ns, name))
}

/// Namespaced attribute.
#[inline]
pub fn attr<'a>(n: Node<'a, '_>, ns: &str, name: &str) -> Option<&'a str> {
    n.attribute((ns, name))
}

/// The element's own leading text (`el.text or ""`).
#[inline]
pub fn text<'a>(n: Node<'a, '_>) -> &'a str {
    n.text().unwrap_or("")
}

/// Concatenated text of descendants with this tag.
pub fn join_text(n: Node, ns: &str, name: &str) -> String {
    let mut s = String::new();
    for t in iter(n, ns, name) {
        s.push_str(text(t));
    }
    s
}

/// Descendants with this tag, not looking inside nested `stop` elements. A matching `stop` element itself
/// is yielded but not entered. The element itself is not considered.
pub fn iter_outside<'a, 'i>(
    n: Node<'a, 'i>,
    ns: &str,
    name: &str,
    stop: (&str, &str),
) -> Vec<Node<'a, 'i>> {
    let mut out = Vec::new();
    let mut stack: Vec<Node<'a, 'i>> = kids(n).collect();
    stack.reverse();
    while let Some(node) = stack.pop() {
        let is_stop = is(node, stop.0, stop.1);
        if is(node, ns, name) {
            out.push(node);
            if ns == stop.0 && name == stop.1 {
                continue;
            }
        }
        if is_stop {
            continue;
        }
        let start = stack.len();
        stack.extend(kids(node));
        if let Some(added) = stack.get_mut(start..) {
            added.reverse();
        }
    }
    out
}

/// A toggle property element (`<w:b/>`, `<w:vanish w:val="0"/>`): present and not switched off.
pub fn on(n: Option<Node>, ns: &str, attr_name: &str) -> bool {
    match n {
        None => false,
        Some(n) => {
            let v = n
                .attribute((ns, attr_name))
                .filter(|v| !v.is_empty())
                .unwrap_or("true")
                .to_lowercase();
            !matches!(v.as_str(), "0" | "false" | "off" | "none")
        }
    }
}

/// An equation's text (Office Math, in Word and PowerPoint). Runs next to each other are one piece of
/// text, as the reader sees it: Office splits a word into runs where formatting changes ("Mon" + "ey").
/// Separate parts of the formula (a power, a fraction's numerator and denominator, a subscript) are
/// set apart by a space: "π r 2" rather than "πr2".
pub fn math_text(m: Node) -> String {
    let mut s = String::new();
    let mut prev_run: Option<Node> = None;
    for t in iter(m, crate::pkg::M, "t") {
        let run = t.parent_element();
        let glued = match (prev_run, run) {
            (Some(p), Some(r)) => p == r || r.prev_sibling_element() == Some(p),
            _ => false,
        };
        if !glued && !s.is_empty() {
            s.push(' ');
        }
        s.push_str(text(t));
        prev_run = run;
    }
    s.split(crate::util::is_space)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
