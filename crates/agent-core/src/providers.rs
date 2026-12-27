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

/// Rewrites `https://www.lynshen.org/...` (CDN, 100 s read timeout) to direct
/// `https://api.lynshen.org/...` for long-running requests (such as 60–120 s
/// image generation). Every other URL stays untouched.
pub fn prefer_direct_gateway_url(url: &str) -> String {
    let (cdn, direct) = GATEWAY_TWIN_HOSTS[0];
    if let Some(rest) = url.strip_prefix(cdn) {
        if rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') {
            return format!("{direct}{rest}");
        }
    }
    url.to_string()
}

/// Whether an HTTP error status looks like a CDN/proxy error page in front of
/// the server (502/503/504 or Cloudflare 52x/530 without a JSON content-type),
/// rather than the gateway's own JSON error.
pub fn is_gateway_error_status(code: u16, response: &ureq::Response) -> bool {
    let gateway_status = matches!(code, 502..=504 | 520..=527 | 530);
    let content_type = response
        .header("content-type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    gateway_status && !content_type.contains("json")
}

/// Whether a `ureq` result failed at the host/CDN rather than at the server
/// behind it: DNS/connect/TLS/IO/timeout transport failure, or a non-JSON
/// 502/503/504/52x/530 error page.
pub fn is_host_failure(result: &Result<ureq::Response, ureq::Error>) -> bool {
    match result {
        Ok(_) => false,
        Err(ureq::Error::Status(code, response)) => is_gateway_error_status(*code, response),
        Err(ureq::Error::Transport(transport)) => matches!(
            transport.kind(),
            ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Io
        ),
    }
}

/// Body sent with a gateway request through [`send_with_twins`].
#[derive(Clone, Copy)]
pub enum RequestBody<'a> {
    Empty,
    Json(&'a serde_json::Value),
    Bytes(&'a [u8]),
}

#[allow(clippy::result_large_err)]
pub(crate) fn dispatch_request(
    request: ureq::Request,
    body: RequestBody<'_>,
) -> Result<ureq::Response, ureq::Error> {
    match body {
        RequestBody::Empty => request.call(),
        RequestBody::Json(value) => request.send_json(value.clone()),
        RequestBody::Bytes(bytes) => request.send_bytes(bytes),
    }
}

/// Sends a request to `url` through `twins`: routes via the active host and,
/// on a host/CDN failure, switches to the twin host and retries once.
/// Non-gateway hosts and server-level errors (4xx, JSON 5xx) never switch.
#[allow(clippy::result_large_err)]
pub fn send_with_twins(
    twins: &Twins,
    url: &str,
    body: RequestBody<'_>,
    mut build: impl FnMut(&str) -> ureq::Request,
) -> Result<ureq::Response, ureq::Error> {
    let used = twins.route(url);
    let response = dispatch_request(build(&used), body);
    if !is_host_failure(&response) {
        return response;
    }
    match twins.fail(url, &used) {
        Some(twin) => dispatch_request(build(&twin), body),
        None => response,
    }
}

/// [`send_with_twins`] with the LynShen gateway's `www ↔ api` pair.
#[allow(clippy::result_large_err)]
pub fn send_gateway_request(
    url: &str,
    body: RequestBody<'_>,
    build: impl FnMut(&str) -> ureq::Request,
) -> Result<ureq::Response, ureq::Error> {
    send_with_twins(&gateway_twins(), url, body, build)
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
        assert_eq!(
            prefer_direct_gateway_url("https://www.lynshen.org/v1/images/generations"),
            "https://api.lynshen.org/v1/images/generations"
        );
        assert_eq!(
            prefer_direct_gateway_url("https://www.lynshen.org.evil.example/v1"),
            "https://www.lynshen.org.evil.example/v1"
        );
        assert_eq!(
            prefer_direct_gateway_url("https://api.lynshen.org/v1/images/generations"),
            "https://api.lynshen.org/v1/images/generations"
        );
    }

    #[test]
    fn twin_failover_switches_on_cdn_error_page_and_keeps_json_errors() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        fn serve_once(reply: String) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            std::thread::spawn(move || {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(reply.as_bytes());
            });
            format!("http://{addr}")
        }

        // CDN 524 HTML page fails over to twin.
        let primary = serve_once(
            "HTTP/1.1 524 Origin Time-out\r\nContent-Type: text/html\r\nContent-Length: 10\r\nConnection: close\r\n\r\n<html>524!"
                .to_string(),
        );
        let twin = serve_once(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 9\r\nConnection: close\r\n\r\n{\"ok\":1}"
                .to_string(),
        );
        let twins = Twins::new(&[(&primary, &twin)]);
        let resp = send_with_twins(
            &twins,
            &format!("{primary}/v1/test"),
            RequestBody::Empty,
            ureq::get,
        )
        .unwrap();
        assert_eq!(resp.status(), 200);

        // Server JSON 503 stays on primary and does not switch.
        let json_503 = serve_once(
            "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"error\":\"busy\"}"
                .to_string(),
        );
        let dead = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let a = l.local_addr().unwrap();
            drop(l);
            format!("http://{a}")
        };
        let twins = Twins::new(&[(&json_503, &dead)]);
        let err = send_with_twins(
            &twins,
            &format!("{json_503}/v1/test"),
            RequestBody::Empty,
            ureq::get,
        )
        .unwrap_err();
        assert!(matches!(err, ureq::Error::Status(503, _)), "{err}");
    }
}
