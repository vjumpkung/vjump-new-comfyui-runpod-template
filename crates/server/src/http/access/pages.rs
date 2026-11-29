//! Native HTML pages that work before or without the JavaScript bundle.

use std::fmt::Write as _;

use application::comfy_runtime::ActionError;
use axum::{
    Router,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use infrastructure::{
    comfy_runtime::ComfyRuntime,
    system::{LinkKind, ServiceLink, System},
    tunnels::Tunnels,
};
use reqwest::Url;

use super::session::{request_authority, secure};

#[derive(Clone)]
struct SafePage {
    runtime: ComfyRuntime,
    system: System,
    tunnels: Tunnels,
}

pub(super) fn routes(runtime: ComfyRuntime, system: System, tunnels: Tunnels) -> Router {
    Router::new()
        .route("/safe", get(safe_page))
        .route("/safe/{action}", post(safe_action))
        .with_state(SafePage {
            runtime,
            system,
            tunnels,
        })
}

pub(super) async fn stylesheet() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("style.css"),
    )
}

pub(super) fn login(error: Option<&str>) -> Html<String> {
    let notice = notice(error);
    page(
        "Sign in",
        &format!(
            r#"<p>Enter your manager access token.</p>
{notice}<form method="post" action="/login">
<label for="token">Access token</label>
<input type="password" name="token" id="token" autocomplete="current-password" required>
<button type="submit">Sign in</button>
</form>"#
        ),
    )
}

async fn safe_page(
    State(state): State<SafePage>,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> Html<String> {
    let base = page_url(&uri, &headers);
    state.render(base.as_ref(), None)
}

async fn safe_action(
    State(state): State<SafePage>,
    Path(action): Path<String>,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> Response {
    let result = match action.as_str() {
        "start" => state.runtime.start().await,
        "stop" => state.runtime.stop().await,
        "restart" => state.runtime.restart().await,
        _ => return super::error::not_found(),
    };
    if let Err(error) = result {
        let status = match error {
            ActionError::Busy | ActionError::ExternalRuntime => StatusCode::CONFLICT,
            ActionError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let base = page_url(&uri, &headers);
        return (
            status,
            state.render(base.as_ref(), Some(&error.to_string())),
        )
            .into_response();
    }
    Redirect::to("/safe").into_response()
}

impl SafePage {
    fn render(&self, base: Option<&Url>, error: Option<&str>) -> Html<String> {
        let status = self.runtime.snapshot();
        let mut links = String::from(
            r#"<li><a href="/">Open manager</a></li>
<li><a href="/api/v1/outputs/zip">Download all outputs (.zip)</a></li>
<li><a href="/api/v1/logs/download">Download log</a></li>"#,
        );
        for link in self.system.snapshot().links(&self.tunnels.active_links()) {
            if let Some(url) = service_url(&link, base) {
                let _ = writeln!(
                    links,
                    r#"<li><a href="{}">{}</a></li>"#,
                    escape(url.as_str()),
                    escape(&link.label)
                );
            }
        }
        let notice = notice(error);
        page(
            "ComfyUI controls",
            &format!(
                r#"<p>Runtime status <strong>{}</strong></p>
{notice}<form method="post">
<button type="submit" formaction="/safe/start">Start</button>
<button type="submit" formaction="/safe/stop">Stop</button>
<button type="submit" formaction="/safe/restart">Restart</button>
</form>
<ul>{links}</ul>"#,
                status.state.as_str(),
            ),
        )
    }
}

fn page_url(uri: &axum::http::Uri, headers: &axum::http::HeaderMap) -> Option<Url> {
    let authority = request_authority(uri, headers)?;
    let scheme = if secure(uri, headers) {
        "https"
    } else {
        "http"
    };
    Url::parse(&format!("{scheme}://{authority}/")).ok()
}

fn service_url(link: &ServiceLink, base: Option<&Url>) -> Option<Url> {
    let mut url = match link.kind {
        LinkKind::Absolute => Url::parse(link.url.as_deref()?).ok()?,
        LinkKind::SameHost => {
            let mut url = base?.clone();
            url.set_port(Some(link.port)).ok()?;
            url
        }
    };
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(url)
}

fn page(title: &str, body: &str) -> Html<String> {
    Html(format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} · Resource Manager</title>
<link rel="icon" href="data:,">
<link rel="stylesheet" href="/access.css">
</head>
<body>
<main>
<h1>{title}</h1>
{body}
</main>
</body>
</html>"#
    ))
}

fn notice(message: Option<&str>) -> String {
    message.map_or_else(String::new, |message| {
        format!(r#"<p role="alert">{}</p>"#, escape(message))
    })
}

fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}
