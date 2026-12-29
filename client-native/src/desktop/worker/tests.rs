use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
};

// No external network, Windows startup entry or user credentials are involved.
// Test-only store constants are distinct from the desktop client's keys.
#[tokio::test(flavor = "current_thread")]
#[ignore = "needs a Windows user credential vault and loopback adapter"]
async fn local_account_and_rooms() -> Result<()> {
    let server = TcpListener::bind("127.0.0.1:0")?;
    let origin = format!("http://{}", server.local_addr()?);
    let thread = std::thread::spawn(move || {
        let room = json!({"id":"test-1","name":"Gaming","invite_code":"A2B3"});
        let joined = json!({"room":room});
        let token = json!({"token":"fake-local-session"});
        let ok = json!({"ok":true});
        let cases = [
            (
                "POST /api/register",
                201,
                json!({"token":"fake-local-session","refresh_token":"a".repeat(64)}),
            ),
            ("GET /api/rooms ", 401, json!({})),
            ("POST /api/refresh", 200, token.clone()),
            ("GET /api/rooms ", 200, json!([room.clone()])),
            ("POST /api/rooms ", 201, room),
            ("POST /api/rooms/join-by-code", 200, joined.clone()),
            ("POST /api/rooms/test-1/join", 200, joined),
            ("POST /api/refresh", 200, token),
            ("POST /api/session/revoke", 200, ok),
        ];
        for (expected, status, response) in cases {
            let (mut stream, _) = server.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut buf = vec![];
            let mut block = [0; 1024];
            loop {
                let n = stream.read(&mut block).unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&block[..n]);
                if let Some(i) = buf.windows(4).position(|v| v == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&buf[..i]).to_ascii_lowercase();
                    let len = header
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .unwrap_or("0")
                        .parse::<usize>()
                        .unwrap();
                    if buf.len() >= i + 4 + len {
                        break;
                    }
                }
            }
            let request = std::str::from_utf8(&buf).unwrap();
            assert!(request.starts_with(expected));
            if expected.ends_with("refresh") || expected.ends_with("revoke") {
                assert!(request.contains(&"a".repeat(64)) && !request.contains("test-only-123"));
            }
            if !expected.ends_with("refresh") && !expected.ends_with("register") {
                assert!(
                    request
                        .to_ascii_lowercase()
                        .contains("authorization: bearer fake-local-session")
                );
            }
            if expected.ends_with("join-by-code") {
                assert!(request.contains("A2B3"))
            }
            let json = response.to_string();
            write!(stream,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",json.len()).unwrap();
        }
    });
    let (send, rx) = mpsc::channel();
    let ui = Sink {
        window: 0,
        send,
        visible: Arc::new(AtomicBool::new(false)),
    };
    let mut client = Client {
        origin,
        ..Default::default()
    };
    ensure!(store::read().is_none(), "test credential already exists");
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = store::forget();
        }
    }
    let _cleanup = Cleanup;
    client
        .handle(
            Request::Login {
                name: "demo".into(),
                password: "test-only-123".into(),
                register: true,
                remember: true,
            },
            &ui,
        )
        .await?;
    assert!(matches!(rx.try_recv(), Ok(Event::Logged(_, false, true))));
    client.handle(Request::List, &ui).await?;
    assert!(matches!(rx.try_recv(),Ok(Event::Rooms(rooms)) if rooms.len()==1));
    for target in [
        Destination::Create("Gaming".into()),
        Destination::Code("A2B3".into()),
        Destination::Known("test-1".into()),
    ] {
        assert_eq!(client.join(target).await?.invite_code, "A2B3")
    }
    client.close().await;
    let (name, session) = store::read().context("login must survive normal exit")?;
    client
        .handle(Request::Resume { name, session }, &ui)
        .await?;
    assert!(matches!(rx.try_recv(), Ok(Event::Logged(_, true, true))));
    client.handle(Request::Logout, &ui).await?;
    assert!(matches!(rx.try_recv(), Ok(Event::SignedOut(true))));
    assert!(store::read().is_none());
    thread.join().unwrap();
    Ok(())
}
