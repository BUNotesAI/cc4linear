/// Prompt assembly: builds XML-structured prompts from Linear issue data.

#[derive(Debug)]
pub(crate) struct PromptIssue {
    pub identifier: String,
    pub title: String,
    pub description: Option<String>,
    pub url: String,
    pub branch_name: Option<String>,
    pub labels: Vec<String>,
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn assemble(issue: &PromptIssue, comment: Option<&str>, guidance: &[String]) -> String {
    let mut blocks: Vec<String> = Vec::new();

    // <issue> block — always present
    let mut issue_lines = Vec::new();
    issue_lines.push("<issue>".to_owned());
    issue_lines.push(format!(
        "<identifier>{}</identifier>",
        xml_escape(&issue.identifier)
    ));
    issue_lines.push(format!("<title>{}</title>", xml_escape(&issue.title)));
    if let Some(ref desc) = issue.description {
        issue_lines.push(format!("<description>{}</description>", xml_escape(desc)));
    }
    issue_lines.push(format!("<url>{}</url>", xml_escape(&issue.url)));
    if let Some(ref branch) = issue.branch_name {
        issue_lines.push(format!("<branch>{}</branch>", xml_escape(branch)));
    }
    if !issue.labels.is_empty() {
        let joined = issue.labels.iter().map(|l| xml_escape(l)).collect::<Vec<_>>().join(", ");
        issue_lines.push(format!("<labels>{joined}</labels>"));
    }
    issue_lines.push("</issue>".to_owned());
    blocks.push(issue_lines.join("\n"));

    // <guidance> block — omit if empty
    if !guidance.is_empty() {
        let mut lines = vec!["<guidance>".to_owned()];
        for item in guidance {
            lines.push(format!("- {}", xml_escape(item)));
        }
        lines.push("</guidance>".to_owned());
        blocks.push(lines.join("\n"));
    }

    // <task> block — omit if None
    if let Some(c) = comment {
        blocks.push(format!("<task>{}</task>", xml_escape(c)));
    }

    blocks.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_assemble_full_prompt() {
        let issue = PromptIssue {
            identifier: "PROJ-42".into(),
            title: "Fix authentication bug".into(),
            description: Some("Users can't login after password reset".into()),
            url: "https://linear.app/team/issue/PROJ-42".into(),
            branch_name: Some("feat/proj-42-fix-auth".into()),
            labels: vec!["Bug".into(), "Auth".into()],
        };
        let result = assemble(&issue, Some("Please fix this ASAP"), &["Use TDD".into()]);
        let expected = "\
<issue>
<identifier>PROJ-42</identifier>
<title>Fix authentication bug</title>
<description>Users can't login after password reset</description>
<url>https://linear.app/team/issue/PROJ-42</url>
<branch>feat/proj-42-fix-auth</branch>
<labels>Bug, Auth</labels>
</issue>

<guidance>
- Use TDD
</guidance>

<task>Please fix this ASAP</task>";
        assert_eq!(result, expected);
    }

    #[test]
    fn test_assemble_minimal_prompt() {
        let issue = PromptIssue {
            identifier: "MIN-1".into(),
            title: "Minimal issue".into(),
            description: None,
            url: "https://linear.app/team/issue/MIN-1".into(),
            branch_name: None,
            labels: vec![],
        };
        let result = assemble(&issue, None, &[]);
        let expected = "\
<issue>
<identifier>MIN-1</identifier>
<title>Minimal issue</title>
<url>https://linear.app/team/issue/MIN-1</url>
</issue>";
        assert_eq!(result, expected);
    }

    #[test]
    fn test_xml_escaping() {
        let issue = PromptIssue {
            identifier: "ESC-1".into(),
            title: "Fix <div> & \"quote\" > issue".into(),
            description: Some("A < B && C > D".into()),
            url: "https://linear.app/team/issue/ESC-1".into(),
            branch_name: None,
            labels: vec!["<urgent>".into()],
        };
        let result = assemble(&issue, Some("Use & test \"it\""), &[]);
        let expected = "\
<issue>
<identifier>ESC-1</identifier>
<title>Fix &lt;div&gt; &amp; &quot;quote&quot; &gt; issue</title>
<description>A &lt; B &amp;&amp; C &gt; D</description>
<url>https://linear.app/team/issue/ESC-1</url>
<labels>&lt;urgent&gt;</labels>
</issue>

<task>Use &amp; test &quot;it&quot;</task>";
        assert_eq!(result, expected);
    }
}
