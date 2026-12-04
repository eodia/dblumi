//! A small, forgiving XML reader for SQL Server showplans: elements with
//! attributes, entity decoding; text content, comments, processing
//! instructions, CDATA and DOCTYPE are skipped. Namespace prefixes are dropped
//! from element names.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    /// Every descendant named `name`, depth first, without looking inside the
    /// matches themselves.
    pub fn find_all<'a>(&'a self, name: &str, out: &mut Vec<&'a Element>) {
        for c in &self.children {
            if c.name == name {
                out.push(c);
            } else {
                c.find_all(name, out);
            }
        }
    }

    pub fn first(&self, name: &str) -> Option<&Element> {
        let mut out = Vec::new();
        self.find_all(name, &mut out);
        out.into_iter().next()
    }
}

/// Parses a document and returns its root element.
pub fn parse(input: &str) -> Result<Element, String> {
    let s = input.as_bytes();
    let mut i = 0;
    let mut stack: Vec<Element> = vec![Element { name: "#document".into(), ..Element::default() }];
    while i < s.len() {
        if s[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &input[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map(|p| p + 3).ok_or("Commentaire XML non fermé.")?;
        } else if rest.starts_with("<![CDATA[") {
            i += rest.find("]]>").map(|p| p + 3).ok_or("CDATA non fermé.")?;
        } else if rest.starts_with("<?") {
            i += rest.find("?>").map(|p| p + 2).ok_or("Instruction XML non fermée.")?;
        } else if rest.starts_with("<!") {
            i += rest.find('>').map(|p| p + 1).ok_or("Déclaration XML non fermée.")?;
        } else if let Some(close) = rest.strip_prefix("</") {
            let end = close.find('>').ok_or("Balise fermante non terminée.")?;
            let name = local(close[..end].trim());
            let el = stack.pop().ok_or("XML mal formé.")?;
            if el.name != name || stack.is_empty() {
                return Err(format!("Balise fermante inattendue : {name}"));
            }
            if let Some(parent) = stack.last_mut() {
                parent.children.push(el);
            }
            i += 2 + end + 1;
        } else {
            let (el, len, self_closing) = open_tag(&input[i + 1..])?;
            i += 1 + len;
            if self_closing {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(el);
                }
            } else {
                stack.push(el);
            }
        }
    }
    if stack.len() != 1 {
        return Err("XML incomplet.".into());
    }
    stack.pop().and_then(|doc| doc.children.into_iter().next()).ok_or_else(|| "Document XML vide.".into())
}

fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_string()
}

/// Parses `name attr="v" …>` (after the `<`); returns the element, the bytes
/// consumed (through `>`) and whether it was `/>`.
fn open_tag(s: &str) -> Result<(Element, usize, bool), String> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' {
        i += 1;
    }
    let mut el = Element { name: local(&s[..i]), ..Element::default() };
    if el.name.is_empty() {
        return Err("Balise XML sans nom.".into());
    }
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        match b.get(i) {
            None => return Err(format!("Balise {} non terminée.", el.name)),
            Some(b'>') => return Ok((el, i + 1, false)),
            Some(b'/') if b.get(i + 1) == Some(&b'>') => return Ok((el, i + 2, true)),
            _ => {}
        }
        let start = i;
        while i < b.len() && b[i] != b'=' && !b[i].is_ascii_whitespace() && b[i] != b'>' && b[i] != b'/' {
            i += 1;
        }
        let key = s[start..i].to_string();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if b.get(i) != Some(&b'=') {
            // Attribute without value (not valid XML): keep it empty.
            if key.is_empty() {
                i += 1;
            } else {
                el.attrs.push((key, String::new()));
            }
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let quote = *b.get(i).ok_or("Attribut XML non terminé.")?;
        if quote != b'"' && quote != b'\'' {
            return Err(format!("Valeur d'attribut sans guillemets : {key}"));
        }
        let vstart = i + 1;
        let vend = s[vstart..].find(quote as char).map(|p| vstart + p).ok_or("Attribut XML non terminé.")?;
        el.attrs.push((local(&key), decode(&s[vstart..vend])));
        i = vend + 1;
    }
}

/// Decodes the five named entities and numeric character references.
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let Some(end) = rest.find(';').filter(|e| *e <= 12) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_attributes_and_entities() {
        let doc = r#"<?xml version="1.0" encoding="utf-16"?>
<!-- a comment -->
<ShowPlanXML xmlns="http://schemas.microsoft.com/sqlserver/2004/07/showplan" Version="1.5">
  <a:Item Name="x &lt; 1 &amp;&amp; y=&quot;2&quot; &#233;&#xE9;" Empty='' />
  <Group><Item Name="nested"/>text <![CDATA[ <ignored/> ]]></Group>
</ShowPlanXML>"#;
        let root = parse(doc).unwrap();
        assert_eq!(root.name, "ShowPlanXML");
        assert_eq!(root.attr("Version"), Some("1.5"));
        assert_eq!(root.children.len(), 2);
        assert_eq!(root.children[0].attr("Name"), Some("x < 1 && y=\"2\" éé"));
        assert_eq!(root.children[0].attr("Empty"), Some(""));
        let mut items = Vec::new();
        root.find_all("Item", &mut items);
        assert_eq!(items.len(), 2);
        assert_eq!(root.first("Item").and_then(|i| i.attr("Name")).map(|n| n.len()), Some(19));
        assert_eq!(root.child("Group").map(|g| g.children.len()), Some(1));
    }

    #[test]
    fn malformed_documents_are_errors() {
        assert!(parse("<a><b></a>").is_err());
        assert!(parse("<a>").is_err());
        assert!(parse("").is_err());
        assert!(parse("<a x=1/>").is_err());
        assert_eq!(decode("a & b &bogus; &#0zz;"), "a & b &bogus; &#0zz;");
    }
}
