use serde_norway::{Mapping, Value};

use crate::error::Error;

#[derive(Debug, Clone)]
pub struct Document {
    pub frontmatter: Mapping,
    pub body: String,
}

/// Split optional YAML frontmatter from a Markdown body.
/// Plain Markdown without an opening `---` fence is accepted with empty frontmatter.
pub fn split_document(text: &str) -> Result<Document, Error> {
    let Some(after_open) = text
        .strip_prefix("---\r\n")
        .or_else(|| text.strip_prefix("---\n"))
    else {
        return Ok(Document {
            frontmatter: Mapping::new(),
            body: text.to_owned(),
        });
    };

    if let Some(body) = body_after_closing_fence(after_open) {
        return document_from_yaml("", body);
    }

    let bytes = after_open.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\n' {
            let rest = &after_open[index + 1..];
            if let Some(body) = body_after_closing_fence(rest) {
                return document_from_yaml(&after_open[..=index], body);
            }
        }
        index += 1;
    }

    Err(Error::Frontmatter("missing closing --- fence".into()))
}

fn body_after_closing_fence(at_line_start: &str) -> Option<&str> {
    if let Some(body) = at_line_start.strip_prefix("---\r\n") {
        Some(body)
    } else if let Some(body) = at_line_start.strip_prefix("---\n") {
        Some(body)
    } else if at_line_start == "---" {
        Some("")
    } else {
        None
    }
}

fn document_from_yaml(yaml: &str, body: &str) -> Result<Document, Error> {
    let value: Value = if yaml.trim().is_empty() {
        Value::Mapping(Mapping::new())
    } else {
        serde_norway::from_str(yaml)?
    };
    let frontmatter = match value {
        Value::Mapping(map) => map,
        Value::Null => Mapping::new(),
        _ => return Err(Error::Frontmatter("frontmatter is not a mapping".into())),
    };
    Ok(Document {
        frontmatter,
        body: body.to_owned(),
    })
}

/// Join as `---\n` + serialized YAML + `---\n` + body.
pub fn join_document(doc: &Document) -> Result<String, Error> {
    if doc.frontmatter.is_empty() {
        return Ok(doc.body.clone());
    }
    let mut yaml = serde_norway::to_string(&Value::Mapping(doc.frontmatter.clone()))?;
    if let Some(rest) = yaml.strip_prefix("---\n") {
        yaml = rest.to_owned();
    }
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    let mut out = String::with_capacity(yaml.len() + doc.body.len() + 8);
    out.push_str("---\n");
    out.push_str(&yaml);
    out.push_str("---\n");
    out.push_str(&doc.body);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{Document, join_document, split_document};
    use serde_norway::{Mapping, Value};

    #[test]
    fn parses_plain_markdown_without_frontmatter() {
        let doc = split_document("# Hello\nbody\n").unwrap();
        assert!(
            doc.frontmatter.is_empty(),
            "plain markdown has no frontmatter"
        );
        assert_eq!(doc.body, "# Hello\nbody\n", "body stays intact");
    }

    #[test]
    fn round_trips_frontmatter_and_body() {
        let mut map = Mapping::new();
        map.insert(
            Value::String("title".into()),
            Value::String("Example".into()),
        );
        let joined = join_document(&Document {
            frontmatter: map,
            body: "line 1\nline 2\n".into(),
        })
        .unwrap();
        let parsed = split_document(&joined).unwrap();
        assert_eq!(
            parsed.frontmatter.get(Value::String("title".into())),
            Some(&Value::String("Example".into())),
            "title survives round trip"
        );
        assert_eq!(parsed.body, "line 1\nline 2\n", "body survives round trip");
    }

    #[test]
    fn rejects_unclosed_frontmatter_fence() {
        let err = split_document("---\ntitle: broken\nbody").unwrap_err();
        assert_eq!(
            err.code(),
            "frontmatter",
            "unclosed fence is a frontmatter error"
        );
    }
}
