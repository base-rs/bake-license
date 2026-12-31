// Released under the MIT License.
// Copyright, 2026, by Samuel Williams.

//! Which authors are credited: people, and not bots or AI coding agents, which hold no copyright in what they write.

/// Gemini CLI writes no trailer of its own, and the address some projects credit it with, `218195315+gemini-cli@users.noreply.github.com`, is a GitHub user's, which no source shows Google holds, so it is not listed.
///
/// The emails that AI coding agents write as a commit's author or in its `Co-authored-by` trailers, as their makers document them or their commits show them. Each is matched whole, ignoring ASCII case, after the mailmap has mapped it, so a person's own address is never matched, nor is any other `users.noreply.github.com` address, which a person's GitHub account gives.
const AGENT_EMAILS: &[&str] = &[
    // Claude Code: "Claude Code adds `Co-Authored-By: <name> <noreply@anthropic.com>`", https://code.claude.com/docs/en/settings-reference#attribution-commit.
    "noreply@anthropic.com",
    // Cursor: "Cloud Agents author and commit as `Cursor Agent <cursoragent@cursor.com>`", https://cursor.com/docs/cloud-agent/security-network, and its editor adds `Co-authored-by: Cursor <cursoragent@cursor.com>`, https://forum.cursor.com/t/177211.
    "cursoragent@cursor.com",
    // GitHub Copilot, whose GitHub account, `Copilot`, is a bot without a `[bot]` suffix, as the GitHub API, `/user/ID`, gives each of these IDs: `Co-authored-by: Copilot <223556219+Copilot@users.noreply.github.com>`, https://github.com/github/copilot-sdk/issues/1172; `198982749+Copilot@users.noreply.github.com`, which its coding agent, `copilot-swe-agent[bot]`, writes, https://github.com/google/eme_logger/blob/main/AGENT-ATTRIBUTION.md; and `Co-authored-by: Copilot Autofix powered by AI <175728472+Copilot@users.noreply.github.com>`, https://github.com/GiveProtocolFoundation/give-protocol-webapp/commit/d6aff1ee1687a6d8c0ab9f784183aa2f0e3a5e4a.
    "175728472+copilot@users.noreply.github.com",
    "198982749+copilot@users.noreply.github.com",
    "223556219+copilot@users.noreply.github.com",
    // OpenAI Codex: "If `commit_attribution` is omitted, Codex uses `Codex <noreply@openai.com>`", https://github.com/openai/codex/blob/566f2cb61220342871ea63afee2322490ecc5d0e/docs/config.md#commit-attribution, and OpenAI's own commit skill uses `Codex <codex@openai.com>`, https://github.com/openai/symphony/blob/main/.codex/skills/commit/SKILL.md.
    "noreply@openai.com",
    "codex@openai.com",
    // Aider: `Co-authored-by: aider (<model>) <aider@aider.chat>`, https://github.com/Aider-AI/aider/blob/main/aider/repo.py, and, before v0.85.0, `<noreply@aider.chat>`, https://github.com/Aider-AI/aider/blob/v0.84.0/aider/repo.py.
    "aider@aider.chat",
    "noreply@aider.chat",
    // Warp: `Co-Authored-By: Warp <agent@warp.dev>`, https://github.com/warpdotdev/warp/commit/1f1ad699719fda0020d6e2a1531c8a8265e0f82e.
    "agent@warp.dev",
];

/// Whether an author, by their name and email as the mailmap gives them, is credited: not when the name is empty or a bot's, ending in `[bot]`, nor when the email is an AI coding agent's, one of `AGENT_EMAILS`, or a GitHub App's, `ID+NAME[bot]@users.noreply.github.com`, which agents such as Devin, `devin-ai-integration[bot]`, and Jules, `google-labs-jules[bot]`, write under other names, and which no person's account has, since a GitHub username cannot hold brackets.
pub(crate) fn is_credited(name: &str, email: Option<&str>) -> bool {
    !name.is_empty() && !name.ends_with("[bot]") && !email.is_some_and(is_agent_email)
}

fn is_agent_email(email: &str) -> bool {
    AGENT_EMAILS
        .iter()
        .any(|agent| agent.eq_ignore_ascii_case(email))
        || email.rsplit_once('@').is_some_and(|(local, domain)| {
            local.ends_with("[bot]") && domain.eq_ignore_ascii_case("users.noreply.github.com")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credits_people_and_not_bots_or_agents() {
        for (name, email) in [
            ("Alice", None),
            ("Alice", Some("alice@example.com")),
            // A person's GitHub address, with or without an ID, even one named like an agent's.
            ("Alice", Some("12345+alice@users.noreply.github.com")),
            ("Copilot", Some("copilot@users.noreply.github.com")),
            ("Claude", Some("1+claude@users.noreply.github.com")),
            (
                "Gemini",
                Some("218195315+gemini-cli@users.noreply.github.com"),
            ),
            // A name alone does not make an agent.
            ("Claude", Some("claude@example.com")),
            ("Claude", None),
            ("Devin AI", Some("devin@example.com")),
            // Another domain's `[bot]` address, or an agent's address with more, is not GitHub's or an agent's.
            ("Builder", Some("builder[bot]@example.com")),
            ("Alice", Some("alice.noreply@anthropic.com")),
            ("Alice", Some("noreply@anthropic.com.example")),
        ] {
            assert!(is_credited(name, email), "{name} {email:?}");
        }
        for (name, email) in [
            ("", None),
            ("builder[bot]", None),
            ("builder[bot]", Some("builder@example.com")),
            ("Claude Opus 5.5", Some("noreply@anthropic.com")),
            ("Claude", Some("NoReply@Anthropic.com")),
            ("Cursor Agent", Some("cursoragent@cursor.com")),
            (
                "Copilot",
                Some("223556219+Copilot@users.noreply.github.com"),
            ),
            (
                "Copilot",
                Some("198982749+Copilot@users.noreply.github.com"),
            ),
            ("Codex", Some("noreply@openai.com")),
            ("Codex", Some("codex@openai.com")),
            (
                "Copilot Autofix powered by AI",
                Some("175728472+Copilot@users.noreply.github.com"),
            ),
            ("aider (gpt-4o)", Some("aider@aider.chat")),
            ("aider (gpt-4o)", Some("noreply@aider.chat")),
            ("Warp", Some("agent@warp.dev")),
            (
                "Devin AI",
                Some("158243242+devin-ai-integration[bot]@users.noreply.github.com"),
            ),
            (
                "Jules",
                Some("161369871+google-labs-jules[bot]@users.noreply.github.com"),
            ),
            (
                "Codex",
                Some("chatgpt-codex-connector[bot]@users.noreply.github.com"),
            ),
        ] {
            assert!(!is_credited(name, email), "{name} {email:?}");
        }
    }
}
