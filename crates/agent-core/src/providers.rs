//! LynShen's own provider template, layered over the shared kit's built-ins.
//!
//! The gateway endpoint is LynShen's, so it lives here rather than in
//! `llm-provider-kit`; everything else comes from the kit's template list.

use llm_provider_kit::providers::GPT_MODELS;
use llm_provider_kit::twins::Twins;
use llm_provider_kit::{Protocol, ProviderTemplate};

/// Name this client presents where a provider expects one: the Codex
/// `originator` header and the Z.ai API-key label minted at login.
pub const CLIENT_NAME: &str = "lynshen";

/// The LynShen gateway: the OpenAI Responses API serving the gpt-5 family (plus
/// claude-* models, which users configure by name).
pub const LYNSHEN_TEMPLATE: ProviderTemplate = ProviderTemplate {
    id: "lynshen",
    base_url: "https://api.lynshen.org/v1",
    protocol: Protocol::OpenAiResponses,
    models: GPT_MODELS,
};

/// Template lookup: the LynShen gateway first, then the kit's built-ins.
pub fn template(id: &str) -> Option<&'static ProviderTemplate> {
    if id == LYNSHEN_TEMPLATE.id {
        return Some(&LYNSHEN_TEMPLATE);
    }
    llm_provider_kit::providers::template(id)
}

/// Every template in picker order — LynShen's gateway, then the kit's.
pub fn templates() -> impl Iterator<Item = &'static ProviderTemplate> {
    std::iter::once(&LYNSHEN_TEMPLATE).chain(llm_provider_kit::templates())
}

/// The LynShen gateway's two names: www, through the CDN, and api, the
/// server itself. A request whose host does not answer goes to the same path
/// on the other one, whichever is configured (see `llm_provider_kit::twins`).
pub const GATEWAY_TWIN_HOSTS: [(&str, &str); 1] =
    [("https://www.lynshen.org", "https://api.lynshen.org")];

/// The gateway's names as the transport takes them.
pub fn gateway_twins() -> Twins {
    Twins::new(&GATEWAY_TWIN_HOSTS)
}

/// Providers that are the LynShen gateway: `lynshen` (the CLI's login) and
/// `monoize` (the desktop's, configured "chat").
pub fn is_gateway(provider: &str) -> bool {
    matches!(provider, "lynshen" | "monoize")
}

/// An OpenAI model, which the gateway serves over Responses: gpt-* and
/// chatgpt-*, the o-series (o1, o3-pro, o4-mini…) and the Codex models.
pub fn is_openai_model(model: &str) -> bool {
    let model = model.trim().to_ascii_lowercase();
    let model = model.rsplit('/').next().unwrap_or(&model);
    let o_series = model.strip_prefix('o').is_some_and(|rest| {
        rest.chars().next().is_some_and(|c| c.is_ascii_digit())
            && rest
                .chars()
                .find(|c| !c.is_ascii_digit())
                .is_none_or(|c| c == '-')
    });
    model.starts_with("gpt-")
        || model.starts_with("chatgpt-")
        || model.starts_with("codex-")
        || model.contains("-codex")
        || o_series
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_models_are_told_from_the_others() {
        for model in [
            "gpt-5.5",
            "gpt-6.1-sol",
            "GPT-5-mini",
            "chatgpt-4o-latest",
            "o1",
            "o3-pro",
            "o4-mini",
            "gpt-5.3-codex",
            "codex-mini-latest",
            "openai/gpt-5.5",
        ] {
            assert!(is_openai_model(model), "{model}");
        }
        for model in [
            "claude-opus-5-5",
            "deepseek-v4.1-flash",
            "glm-5.3",
            "qwen3-coder",
            "kimi-k3",
            "omni-moderation",
            "olmo-2",
            "gemini-3-pro",
            "",
        ] {
            assert!(!is_openai_model(model), "{model}");
        }
    }

    #[test]
    fn the_gateway_twins_are_www_and_api() {
        let twins = gateway_twins();
        assert_eq!(
            twins.twin_of("https://www.lynshen.org/v1/responses"),
            Some("https://api.lynshen.org")
        );
        assert_eq!(
            twins.twin_of("https://api.lynshen.org/new/v1"),
            Some("https://www.lynshen.org")
        );
        assert_eq!(twins.twin_of("https://app.lynshen.org/v1"), None);
        assert!(is_gateway("monoize") && is_gateway("lynshen") && !is_gateway("openai"));
    }
}
