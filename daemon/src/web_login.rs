//! Optional web page to connect (or re-connect) the Qobuz account from any browser on the LAN.
//!
//! Enabled with `--login-port` / `QOBUZ_LOGIN_PORT`. The page shows which account the renderer
//! uses and links to Qobuz's own sign-in page (the same OAuth flow as the web player), with
//! this page as the redirect target. The token obtained is written to `--token-file` /
//! `QOBUZ_TOKEN_FILE` (it takes precedence over QOBUZ_USER_AUTH_TOKEN), then the process exits
//! so that its supervisor (systemd or the speaker's shepherdd) restarts it with the new account.
//!
//! No password ever goes through this page. Anyone who can open it on the LAN can switch the
//! renderer to their own account (but cannot read the current token).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::models::UserSession;
use crate::qobuz::QobuzClient;

/// Exit code used after a successful login: the supervisor restarts us with the new token.
pub const EXIT_RESTART: i32 = 3;

#[derive(Clone)]
pub struct LoginConfig
{
    pub port: u16,
    pub token_file: PathBuf,
    pub device_name: String,
    pub app_id: Option<String>,
}

#[derive(Clone)]
struct Account
{
    name: String,
    offer: String,
}

static ACCOUNT: OnceLock<Mutex<Option<Account>>> = OnceLock::new();
static STARTUP_ERROR: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// Record the account in use (shown on the page).
pub fn set_account(session: &UserSession)
{
    let name = if session.display_name.trim().is_empty()
    {
        format!("#{}", session.user_id)
    }
    else
    {
        session.display_name.clone()
    };
    *ACCOUNT.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(Account {
        name,
        offer: session.subscription_label.clone(),
    });
}

/// Record why the renderer could not start (e.g. expired token), shown on the page.
pub fn set_startup_error(err: &str)
{
    *STARTUP_ERROR.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(err.to_string());
}

/// Token saved by a previous web login, if any.
pub fn read_token_file(path: &Path) -> Option<String>
{
    let token = std::fs::read_to_string(path).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_string())
}

pub fn spawn(cfg: LoginConfig)
{
    tokio::spawn(async move {
        let listener = match TcpListener::bind(("0.0.0.0", cfg.port)).await
        {
            Ok(l) => l,
            Err(err) =>
            {
                log::error!("login page: cannot listen on port {}: {err}", cfg.port);
                return;
            }
        };
        log::warn!("login page: http://<this host>:{}/", cfg.port);
        loop
        {
            let Ok((stream, _)) = listener.accept().await
            else
            {
                continue;
            };
            let cfg = cfg.clone();
            tokio::spawn(async move {
                if let Err(err) = handle(stream, &cfg).await
                {
                    log::warn!("login page: {err:#}");
                }
            });
        }
    });
}

struct Request
{
    path: String,
    query: Vec<(String, String)>,
    host: Option<String>,
    french: bool,
}

impl Request
{
    fn param(&self, key: &str) -> Option<&str>
    {
        self.query
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

async fn read_request(stream: &mut TcpStream) -> Result<Request>
{
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n")
    {
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk))
            .await
            .context("request timeout")??;
        if n == 0
        {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 16 * 1024
        {
            return Err(anyhow!("request too large"));
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default();
    if method != "GET"
    {
        return Err(anyhow!("unsupported method {method}"));
    }
    let target = parts.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut host = None;
    let mut french = false;
    for line in lines
    {
        let Some((k, v)) = line.split_once(':')
        else
        {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str()
        {
            "host" => host = Some(v.trim().to_string()),
            "accept-language" => french = v.trim().to_ascii_lowercase().starts_with("fr"),
            _ =>
            {}
        }
    }
    Ok(Request {
        path: path.to_string(),
        query: parse_query(query),
        host,
        french,
    })
}

fn parse_query(query: &str) -> Vec<(String, String)>
{
    query
        .split('&')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let v = v.replace('+', " ");
            Some((
                urlencoding::decode(k).ok()?.into_owned(),
                urlencoding::decode(&v).ok()?.into_owned(),
            ))
        })
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

/// Authorization code from a callback query, or from an address/code pasted by the user.
fn code_from_pasted(text: &str) -> Option<String>
{
    let text = text.trim().trim_matches(|c| c == '"' || c == '\'' || c == '<' || c == '>');
    if let Some((_, query)) = text.split_once('?')
    {
        return parse_query(query)
            .into_iter()
            .find(|(k, _)| k == "code_autorisation" || k == "code")
            .map(|(_, v)| v)
            .filter(|v| !v.is_empty());
    }
    if let Some(rest) = text
        .strip_prefix("code_autorisation=")
        .or_else(|| text.strip_prefix("code="))
    {
        return Some(rest.to_string()).filter(|v| !v.is_empty());
    }
    let ok = !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "-_.~".contains(c));
    ok.then(|| text.to_string())
}

/// Host:port the browser used to reach us, if it is safe to put in a URL.
fn safe_host(host: Option<&str>, port: u16) -> String
{
    match host
    {
        Some(h)
            if !h.is_empty()
                && h.len() < 100
                && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)) =>
        {
            h.to_string()
        }
        _ => format!("localhost:{port}"),
    }
}

async fn handle(mut stream: TcpStream, cfg: &LoginConfig) -> Result<()>
{
    let req = read_request(&mut stream).await?;
    let t = Texts::new(req.french);

    // Qobuz redirects to our root with ?code_autorisation=...; /paste?u=... is the manual fallback.
    let code = match req.path.as_str()
    {
        "/" => req
            .param("code_autorisation")
            .or_else(|| req.param("code"))
            .map(str::to_string),
        "/paste" => match req.param("u").and_then(code_from_pasted)
        {
            Some(c) => Some(c),
            None => return respond(&mut stream, 400, &page(&t, t.no_code, "", false)).await,
        },
        "/login" =>
        {
            let host = safe_host(req.host.as_deref(), cfg.port);
            let app_id = match &cfg.app_id
            {
                Some(id) => id.clone(),
                None => web_app_id().await?,
            };
            let url = format!(
                "https://www.qobuz.com/signin/oauth?ext_app_id={}&redirect_url={}",
                app_id,
                urlencoding::encode(&format!("http://{host}/")),
            );
            return redirect(&mut stream, &url).await;
        }
        _ => return respond(&mut stream, 404, &page(&t, "404", "", false)).await,
    };

    let Some(code) = code
    else
    {
        return respond(&mut stream, 200, &status_page(&t, cfg)).await;
    };

    match exchange(&code).await
    {
        Ok(session) =>
        {
            save_token(&cfg.token_file, &session.user_auth_token)?;
            log::warn!(
                "login page: Qobuz account changed to {} ({}); restarting to apply it",
                session.display_name,
                session.subscription_label
            );
            let body = format!(
                "<p>{} <b>{}</b> ({})</p><p>{}</p>",
                t.connected_as,
                html(&session.display_name),
                html(&session.subscription_label),
                t.restarting
            );
            respond(&mut stream, 200, &page(&t, t.done_title, &body, false)).await?;
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                std::process::exit(EXIT_RESTART);
            });
            Ok(())
        }
        Err(err) =>
        {
            log::warn!("login page: code exchange failed: {err:#}");
            let body = format!("<p>{}</p><p><code>{}</code></p>", t.failed, html(&format!("{err:#}")));
            respond(&mut stream, 502, &page(&t, t.failed_title, &body, true)).await
        }
    }
}

async fn web_app_id() -> Result<String>
{
    let client = QobuzClient::new().context("create Qobuz API client")?;
    client.init().await.context("read Qobuz web player settings")?;
    client.app_id().await.context("read Qobuz app id")
}

async fn exchange(code: &str) -> Result<UserSession>
{
    let client = QobuzClient::new().context("create Qobuz API client")?;
    client.init().await.context("read Qobuz web player settings")?;
    client
        .login_with_oauth_code(code)
        .await
        .context("exchange the authorization code")
}

fn save_token(path: &Path, token: &str) -> Result<()>
{
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;

    let tmp = path.with_extension("tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    opts.mode(0o600);
    let mut f = opts
        .open(&tmp)
        .with_context(|| format!("write {}", tmp.display()))?;
    f.write_all(token.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    Ok(())
}

fn status_page(t: &Texts, cfg: &LoginConfig) -> String
{
    let account = ACCOUNT
        .get()
        .and_then(|m| m.lock().unwrap().clone());
    let error = STARTUP_ERROR
        .get()
        .and_then(|m| m.lock().unwrap().clone());
    let mut body = format!("<p>{} <b>{}</b></p>", t.device, html(&cfg.device_name));
    match (&account, &error)
    {
        (Some(a), _) =>
        {
            body += &format!("<p>{} <b>{}</b> ({})</p>", t.account, html(&a.name), html(&a.offer))
        }
        (None, Some(e)) => body += &format!("<p class=err>{} <code>{}</code></p>", t.not_connected, html(e)),
        (None, None) => body += &format!("<p>{}</p>", t.starting),
    }
    page(t, t.title, &body, true)
}

fn page(t: &Texts, title: &str, body: &str, with_login: bool) -> String
{
    let login = if with_login
    {
        format!(
            "<p><a class=btn href=\"/login\">{}</a></p><p class=small>{}</p>\
             <details><summary>{}</summary><p class=small>{}</p>\
             <form action=\"/paste\"><input name=u size=40 placeholder=\"http://...?code_autorisation=...\">\
             <button>OK</button></form></details>",
            t.login_button, t.login_help, t.paste_title, t.paste_help
        )
    }
    else
    {
        String::new()
    };
    format!(
        "<!doctype html><html lang={lang}><head><meta charset=utf-8>\
         <meta name=viewport content=\"width=device-width,initial-scale=1\"><title>{title}</title><style>\
         body{{font-family:system-ui,sans-serif;max-width:34em;margin:2em auto;padding:0 1em;line-height:1.5}}\
         .btn{{display:inline-block;background:#000;color:#fff;padding:.6em 1.2em;border-radius:.4em;text-decoration:none}}\
         .small{{font-size:.9em;color:#555}} .err{{color:#a00}} input{{max-width:100%}}\
         @media(prefers-color-scheme:dark){{body{{background:#111;color:#eee}}.btn{{background:#eee;color:#000}}.small{{color:#aaa}}}}\
         </style></head><body><h2>{title}</h2>{body}{login}</body></html>",
        lang = t.lang,
    )
}

fn html(s: &str) -> String
{
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn respond(stream: &mut TcpStream, status: u16, body: &str) -> Result<()>
{
    let reason = match status
    {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Bad Gateway",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\n\
         cache-control: no-store\r\nconnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    let _ = stream.shutdown().await;
    Ok(())
}

async fn redirect(stream: &mut TcpStream, url: &str) -> Result<()>
{
    let head = format!(
        "HTTP/1.1 302 Found\r\nlocation: {url}\r\ncontent-length: 0\r\ncache-control: no-store\r\n\
         connection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).await?;
    let _ = stream.shutdown().await;
    Ok(())
}

struct Texts
{
    lang: &'static str,
    title: &'static str,
    device: &'static str,
    account: &'static str,
    not_connected: &'static str,
    starting: &'static str,
    login_button: &'static str,
    login_help: &'static str,
    paste_title: &'static str,
    paste_help: &'static str,
    connected_as: &'static str,
    restarting: &'static str,
    done_title: &'static str,
    failed_title: &'static str,
    failed: &'static str,
    no_code: &'static str,
}

impl Texts
{
    fn new(french: bool) -> Self
    {
        if french
        {
            Self {
                lang: "fr",
                title: "Qobuz Connect",
                device: "Appareil :",
                account: "Compte Qobuz :",
                not_connected: "Non connecté :",
                starting: "Démarrage en cours…",
                login_button: "Se connecter à Qobuz",
                login_help: "Ouvre la page de connexion de qobuz.com. Le compte choisi remplace le compte \
                             actuel ; l'appareil apparaîtra ensuite dans les apps Qobuz de ce compte.",
                paste_title: "La page de retour ne s'ouvre pas ?",
                paste_help: "Après la connexion, si le navigateur affiche une erreur, copiez l'adresse \
                             complète de cette page d'erreur (elle contient code_autorisation=…) et collez-la ici.",
                connected_as: "Connecté :",
                restarting: "Le service redémarre avec ce compte (une dizaine de secondes).",
                done_title: "C'est fait",
                failed_title: "Échec",
                failed: "Qobuz a refusé le code (déjà utilisé ou expiré ?). Recommencez la connexion.",
                no_code: "Aucun code trouvé dans ce qui a été collé.",
            }
        }
        else
        {
            Self {
                lang: "en",
                title: "Qobuz Connect",
                device: "Device:",
                account: "Qobuz account:",
                not_connected: "Not connected:",
                starting: "Starting…",
                login_button: "Sign in to Qobuz",
                login_help: "Opens the qobuz.com sign-in page. The account you choose replaces the current \
                             one; the device then shows up in that account's Qobuz apps.",
                paste_title: "The return page does not open?",
                paste_help: "After signing in, if the browser shows an error, copy the full address of that \
                             error page (it contains code_autorisation=…) and paste it here.",
                connected_as: "Connected:",
                restarting: "The service restarts with this account (about ten seconds).",
                done_title: "Done",
                failed_title: "Failed",
                failed: "Qobuz rejected the code (already used or expired?). Please sign in again.",
                no_code: "No code found in what was pasted.",
            }
        }
    }
}

#[cfg(test)]
mod tests
{
    use super::*;

    #[test]
    fn pasted_codes()
    {
        assert_eq!(
            code_from_pasted("http://127.0.0.1:53682/callback?code_autorisation=abc&x=1").as_deref(),
            Some("abc")
        );
        assert_eq!(code_from_pasted("http://10.0.0.5:8001/?code=zz9").as_deref(), Some("zz9"));
        assert_eq!(code_from_pasted(" abc123 ").as_deref(), Some("abc123"));
        assert_eq!(code_from_pasted("code_autorisation=q7").as_deref(), Some("q7"));
        assert_eq!(code_from_pasted("http://x/?foo=1"), None);
        assert_eq!(code_from_pasted("hello world"), None);
        assert_eq!(code_from_pasted(""), None);
    }

    #[test]
    fn hosts()
    {
        assert_eq!(safe_host(Some("10.7.0.2:8001"), 8001), "10.7.0.2:8001");
        assert_eq!(safe_host(Some("evil\"><script>"), 8001), "localhost:8001");
        assert_eq!(safe_host(None, 8001), "localhost:8001");
    }
}
