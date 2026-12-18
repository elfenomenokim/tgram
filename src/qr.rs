//! Interactive login with Telegram's one-time QR flow. No link on stdout,
//! in arguments, in files, or in a subprocess.
use crate::{Config, Error, Result, session::AppSession, watch::Updates};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use grammers_client::{
    Client,
    client::PasswordToken,
    peer::User,
    tl::{enums as e, functions as f},
};
use grammers_session::{Session, updates::UpdatesLike};
use qrcodegen::{QrCode, QrCodeEcc};
use std::{
    io::{self, Write},
    time::Duration,
};

struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = write!(io::stderr(), "\x1b[0m\x1b[2J\x1b[H\x1b[?1049l");
    }
}
fn render(token: &[u8]) -> Result<String> {
    let url = format!("tg://login?token={}", URL_SAFE_NO_PAD.encode(token));
    let qr = QrCode::encode_binary(url.as_bytes(), QrCodeEcc::Medium).map_err(|_| failed())?;
    let mut buf = String::new();
    for y in (-4..qr.size() + 4).step_by(2) {
        for x in -4..qr.size() + 4 {
            buf.push(match (qr.get_module(x, y), qr.get_module(x, y + 1)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                _ => ' ',
            })
        }
        buf.push('\n');
    }
    Ok(buf)
}
fn approved(u: &UpdatesLike) -> bool {
    let yes = |v: &e::Update| matches!(v, e::Update::LoginToken);
    match u {
        UpdatesLike::Updates(e::Updates::UpdateShort(v)) => yes(&v.update),
        UpdatesLike::Updates(e::Updates::Updates(v)) => v.updates.iter().any(yes),
        UpdatesLike::Updates(e::Updates::Combined(v)) => v.updates.iter().any(yes),
        _ => false,
    }
}
fn failed() -> Error {
    Error::new(
        "qr_incomplete",
        "Sign-in was not confirmed. Check devices in the mobile app.",
    )
}
async fn wait(token: &[u8], expires: i32, updates: &mut Updates) -> Result<()> {
    let ttl = (i64::from(expires) - jiff::Timestamp::now().as_second())
        .clamp(0, 60)
        .unsigned_abs();
    let code = render(token)?;
    let _screen = Screen;
    write!(
        io::stderr(),
        "\x1b[?1049h\x1b[2J\x1b[HDevices > Link Desktop Device ({ttl}s)\n\x1b[30;107m{code}\x1b[0m"
    )?;
    tokio::time::timeout(Duration::from_secs(ttl), async {
        while let Some(raw) = updates.recv().await {
            if approved(&raw) {
                return Ok(());
            }
            if matches!(raw, UpdatesLike::ConnectionClosed) {
                break;
            }
        }
        Err(failed())
    })
    .await
    .map_err(|_| Error::new("qr_expired", "Start login again for a fresh QR."))?
}

pub async fn login(
    c: &Client,
    cfg: &Config,
    session: &AppSession,
    updates: &mut Updates,
) -> Result<User> {
    use e::auth::LoginToken::*;
    let export = f::auth::ExportLoginToken {
        api_id: cfg.api_id,
        api_hash: cfg.hash.clone(),
        except_ids: vec![],
    };
    let mut response = c.invoke(&export).await;
    if let Ok(Token(qr)) = &response {
        wait(&qr.token, qr.expires, updates).await?;
        response = c.invoke(&export).await;
    }
    if let Ok(MigrateTo(t)) = response {
        session
            .set_home_dc_id(t.dc_id)
            .await
            .map_err(|_| failed())?;
        response = c
            .invoke(&f::auth::ImportLoginToken { token: t.token })
            .await;
    }
    match response {
        Ok(Success(v)) => {
            let e::auth::Authorization::Authorization(auth) = v.authorization else {
                return Err(failed());
            };
            let user = User::from_raw(c, auth.user.clone());
            if !user.is_self() || user.is_bot() {
                return Err(failed());
            }
            session
                .cache_peer(auth.user.into())
                .await
                .map_err(|_| failed())?;
            Ok(user)
        }
        Err(e) if e.is("SESSION_PASSWORD_NEEDED") => {
            let e::account::Password::Password(password) =
                c.invoke(&f::account::GetPassword {}).await?;
            Ok(c.check_password(
                PasswordToken::new(password),
                rpassword::prompt_password("Two-step password: ")?,
            )
            .await?)
        }
        Err(e) => Err(e.into()),
        _ => Err(failed()),
    }
}

#[test]
fn private_symbol_and_only_login_notification() {
    let code = render(&[0x42; 32]).unwrap();
    assert!(code.lines().count() > 14);
    assert!(code.chars().all(|v| " █▀▄\n".contains(v)));
    assert!(!approved(&UpdatesLike::ConnectionClosed));
    assert!(approved(&UpdatesLike::Updates(e::Updates::UpdateShort(
        grammers_client::tl::types::UpdateShort {
            update: e::Update::LoginToken,
            date: 0
        }
    ))));
}
