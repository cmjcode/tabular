//! Urutan backend AI untuk satu review: pilihan pengguna, lalu backend siap
//! lainnya bila yang sekarang gagal sebelum mengirim teks.

use crate::config::ChatTarget;

/// `chosen` lalu backend siap lainnya: API dulu, kemudian CLI menurut urutan
/// `ready`. Tanpa duplikat.
pub fn review_chain(chosen: ChatTarget, ready: &[ChatTarget]) -> Vec<ChatTarget> {
    let mut out = vec![chosen];
    let api = ready.iter().filter(|t| **t == ChatTarget::Api);
    let cli = ready.iter().filter(|t| **t != ChatTarget::Api);
    for t in api.chain(cli) {
        if !out.contains(t) {
            out.push(*t);
        }
    }
    out
}

/// Alasan kegagalan satu baris, cukup pendek untuk baris status.
pub fn short_reason(error: &str) -> String {
    const MAX: usize = 120;
    let line = error
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("unknown error");
    if line.chars().count() <= MAX {
        return line.trim_end_matches('.').to_string();
    }
    let cut: String = line.chars().take(MAX).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CliAgentKind;

    #[test]
    fn review_chain_order_and_dedup() {
        let claude = ChatTarget::Cli(CliAgentKind::ClaudeCode);
        let gemini = ChatTarget::Cli(CliAgentKind::GeminiCli);
        let api = ChatTarget::Api;
        assert_eq!(
            review_chain(gemini, &[claude, gemini, api, claude]),
            [gemini, api, claude]
        );
        assert_eq!(review_chain(api, &[api, claude]), [api, claude]);
        assert_eq!(review_chain(api, &[]), [api]);
    }

    #[test]
    fn short_reason_is_one_line() {
        assert_eq!(short_reason("\n  API error 429.\n{json}"), "API error 429");
        assert_eq!(short_reason(""), "unknown error");
        assert_eq!(short_reason(&"é".repeat(300)).chars().count(), 121);
    }
}
