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

pub(crate) fn assemble(
    issue: &PromptIssue,
    comment: Option<&str>,
    guidance: &[String],
) -> String {
    let mut parts = Vec::new();

    // Issue context
    let mut issue_xml = String::from("<issue>\n");
    issue_xml.push_str(&format!(
        "<identifier>{}</identifier>\n",
        xml_escape(&issue.identifier)
    ));
    issue_xml.push_str(&format!("<title>{}</title>\n", xml_escape(&issue.title)));
    if let Some(desc) = &issue.description {
        issue_xml.push_str(&format!(
            "<description>{}</description>\n",
            xml_escape(desc)
        ));
    }
    issue_xml.push_str(&format!("<url>{}</url>\n", xml_escape(&issue.url)));
    if let Some(branch) = &issue.branch_name {
        issue_xml.push_str(&format!("<branch>{}</branch>\n", xml_escape(branch)));
    }
    if !issue.labels.is_empty() {
        issue_xml.push_str(&format!(
            "<labels>{}</labels>\n",
            issue.labels.iter().map(|l| xml_escape(l)).collect::<Vec<_>>().join(", ")
        ));
    }
    issue_xml.push_str("</issue>");
    parts.push(issue_xml);

    if !guidance.is_empty() {
        let items: String = guidance
            .iter()
            .map(|g| format!("- {}", xml_escape(g)))
            .collect::<Vec<_>>()
            .join("\n");
        parts.push(format!("<guidance>\n{items}\n</guidance>"));
    }

    if let Some(comment) = comment {
        parts.push(format!("<task>{}</task>", xml_escape(comment)));
    }

    parts.join("\n\n")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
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
            identifier: "PROJ-1".into(),
            title: "Simple task".into(),
            description: None,
            url: "https://linear.app/x".into(),
            branch_name: None,
            labels: vec![],
        };
        let result = assemble(&issue, None, &[]);
        let expected = "\
<issue>
<identifier>PROJ-1</identifier>
<title>Simple task</title>
<url>https://linear.app/x</url>
</issue>";
        assert_eq!(result, expected);
    }

    #[test]
    fn test_xml_escaping() {
        let issue = PromptIssue {
            identifier: "T-1".into(),
            title: "Fix <script> & \"quotes\"".into(),
            description: None,
            url: "https://example.com".into(),
            branch_name: None,
            labels: vec![],
        };
        let result = assemble(&issue, None, &[]);
        let expected = "\
<issue>
<identifier>T-1</identifier>
<title>Fix &lt;script&gt; &amp; &quot;quotes&quot;</title>
<url>https://example.com</url>
</issue>";
        assert_eq!(result, expected);
    }
}
