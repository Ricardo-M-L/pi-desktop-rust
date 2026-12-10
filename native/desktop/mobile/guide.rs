//! Public, credential-free LAN instructions. Pairing tokens only go to Pi Remote.
use anyhow::{Result, ensure};
use std::{
    io::{Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};

pub(super) fn url(ip: IpAddr, port: u16, zh: bool) -> Option<String> {
    (!ip.is_loopback() && super::server::private(ip)).then(|| {
        format!(
            "http://{}/pair/{}",
            SocketAddr::new(ip, port),
            if zh { "zh" } else { "en" }
        )
    })
}

const EN: &str = r#"<nav>Pi Desktop · Pi Remote <a href="/pair/zh" lang="zh-CN">简体中文</a></nav><h1>Connect your phone</h1><p>Your phone can reach Pi Desktop. Use Pi Remote for Android to finish pairing.</p><ol><li>On the computer, select <b>Pi Remote</b> and create a pairing code.</li><li>On Android, open <b>Pi Remote</b> and choose <b>Scan QR code</b>.</li><li>Scan the code on the computer before the countdown ends.</li></ol><aside>Keep both devices on the same local network. This page cannot access your sessions or grant a device access.</aside>"#;
const ZH: &str = r#"<nav>Pi Desktop · Pi Remote <a href="/pair/en" lang="en">English</a></nav><h1>连接手机</h1><p>手机已能访问这台电脑。请用 Android 版 Pi Remote 完成配对。</p><ol><li>在电脑上切回 <b>Pi Remote</b>，点击<b>生成配对码</b>。</li><li>在安卓手机上打开 <b>Pi Remote</b>，选择<b>扫码连接</b>。</li><li>在倒计时结束前，扫描电脑上的配对码。</li></ol><aside>请让两台设备保持在同一局域网。此网页无法读取会话，也不会授权手机访问。</aside>"#;
fn html(zh: bool) -> String {
    let (lang, title, body) = if zh {
        ("zh-CN", "连接手机", ZH)
    } else {
        ("en", "Connect your phone", EN)
    };
    format!(
        r#"<!doctype html><html lang="{lang}"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title} · Pi Desktop</title><style>:root{{color-scheme:light dark}}*{{box-sizing:border-box}}body{{margin:0 auto;padding:2.5rem 1.4rem;max-width:32rem;font:1rem/1.65 system-ui,sans-serif;background:Canvas;color:CanvasText}}nav{{font-size:.875rem;border-bottom:1px solid GrayText;padding-bottom:.75rem}}nav a{{float:right}}h1{{font-size:1.65rem;line-height:1.2;margin:2rem 0 1rem}}ol{{padding-left:1.5rem}}li{{margin:1rem 0}}aside{{border-top:1px solid GrayText;padding-top:1rem;font-size:.88rem}}</style><main>{body}</main></html>"#
    )
}

// Peek only at the disambiguating prefix. In particular, leave /ws completely untouched.
pub(super) fn serve(mut stream: &TcpStream) -> Result<bool> {
    let prefix = b"GET /pair/";
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut peek = [0; 10];
    loop {
        let n = stream.peek(&mut peek)?;
        if n == 0 || !prefix.starts_with(&peek[..n]) {
            return Ok(false);
        }
        if n == prefix.len() {
            break;
        }
        ensure!(Instant::now() < deadline, "Incomplete HTTP request");
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut headers = Vec::new();
    let mut buf = [0; 1024];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero() && headers.len() < 8192,
            "Incomplete HTTP headers"
        );
        stream.set_read_timeout(Some(remaining))?;
        let n = stream.read(&mut buf)?;
        ensure!(n > 0, "Closed HTTP connection");
        headers.extend_from_slice(&buf[..n]);
        if headers.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let uri = headers.split(|&b| b == b' ').nth(1);
    let (status, body) = match uri {
        Some(b"/pair/en") => ("200 OK", html(false)),
        Some(b"/pair/zh") => ("200 OK", html(true)),
        _ => ("404 Not Found", String::new()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{Ipv4Addr, TcpListener},
        thread,
    };
    #[test]
    fn guide_codes_only_point_to_a_reachable_private_interface() {
        for ip in ["127.0.0.1", "::1", "0.0.0.0", "8.8.8.8"] {
            assert!(url(ip.parse().unwrap(), 9000, true).is_none());
        }
        assert_eq!(
            url("fd00::2".parse().unwrap(), 9000, true).as_deref(),
            Some("http://[fd00::2]:9000/pair/zh")
        );
        assert_eq!(
            url("10.0.0.8".parse().unwrap(), 9000, false).as_deref(),
            Some("http://10.0.0.8:9000/pair/en")
        );
    }
    #[test]
    fn fragmented_http_get_serves_both_languages_without_credentials() {
        for lang in ["en", "zh", "xx"] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let server = thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                assert!(serve(&stream).unwrap());
            });
            peer.write_all(b"GET /pa").unwrap();
            thread::sleep(Duration::from_millis(15));
            write!(peer, "ir/{lang} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
            let mut body = String::new();
            peer.read_to_string(&mut body).unwrap();
            server.join().unwrap();
            assert!(body.starts_with(if lang == "xx" {
                "HTTP/1.1 404"
            } else {
                "HTTP/1.1 200"
            }));
            if lang != "xx" {
                assert!(body.contains(if lang == "zh" {
                    "连接手机"
                } else {
                    "Connect your phone"
                }));
            }
            for secret in ["pairToken", "pt_", "pidesk://pair#", "<script"] {
                assert!(!body.contains(secret));
            }
        }
    }
}
