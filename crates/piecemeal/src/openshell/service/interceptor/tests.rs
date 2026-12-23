use super::{REFUSED, UNCLASSIFIED, UNRESOLVED, UNSAFE_FLOW};

const SKILL: &str = include_str!("../../../../../../skills/piecemeal/SKILL.md");

#[test]
fn skill_quotes_refusals() {
    for text in [
        format!("{UNSAFE_FLOW}: {REFUSED}"),
        format!("{UNSAFE_FLOW}: this would let"),
        "Asking again changes nothing. An operator can see which entry permitted each flow, with \
         piecemeal explain"
            .into(),
        format!("## {UNRESOLVED}: {UNCLASSIFIED}"),
    ] {
        assert!(SKILL.contains(&text), "{text}");
    }
}

#[test]
fn skill_frontmatter_is_portable() {
    let rest = SKILL.strip_prefix("---\n").unwrap();
    let (frontmatter, body) = rest.split_once("\n---\n").unwrap();
    assert!(!body.trim().is_empty());
    let lines: Vec<&str> = frontmatter.lines().collect();
    assert_eq!(lines.len(), 2, "{frontmatter}");
    assert_eq!(lines[0], "name: piecemeal");

    let description = lines[1].strip_prefix("description: ").unwrap();
    assert!(!description.is_empty() && description.len() <= 1024);
    assert!(!description.contains(": "), "{description}");
    assert!(!description.contains("Read it before"), "{description}");
    for required in ["PM001", "PM002", "skills_read", "skill_view"] {
        assert!(description.contains(required), "{required}");
    }
}
