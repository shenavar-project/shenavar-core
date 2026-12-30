//! The phone as the app runs it (`shenavar_call`, its own folder and key) beside a desktop's core: linked with
//! the code on the desktop's screen, over this machine's own network address.

use std::ffi::{CStr, CString};
use std::sync::Arc;

use app_core::{AppCore, Clock};
use domain::Date;
use mobile_ffi::{shenavar_call, shenavar_free};
use secrets::MemoryStore;
use serde_json::{Value, json};
use store::{Config, Paths};

fn call(method: &str, args: Value) -> Value {
    let m = CString::new(method).unwrap();
    let a = CString::new(args.to_string()).unwrap();
    // SAFETY: both are NUL-terminated and outlive the call; the answer is freed once.
    let text = unsafe {
        let p = shenavar_call(m.as_ptr(), a.as_ptr());
        let s = CStr::from_ptr(p).to_str().unwrap().to_owned();
        shenavar_free(p);
        s
    };
    serde_json::from_str(&text).unwrap()
}

fn ok(method: &str, args: Value) -> Value {
    let v = call(method, args);
    assert!(v.get("err").is_none(), "{method}: {v}");
    v["ok"].clone()
}

#[test]
fn the_phone_and_the_desktop_hold_the_same_notes() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let url = rt.block_on(async {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let router = mock_elmosanat::sim_router(mock_elmosanat::SimConfig::default());
        tokio::spawn(async move { axum::serve(l, router).await });
        url
    });
    let (dd, pd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let desktop = rt.block_on(async {
        let paths = Paths::in_dir(dd.path());
        let config = Config {
            base_url: url.clone(),
            ..Config::default()
        };
        config.save(&paths.config).unwrap();
        let secrets = Arc::new(MemoryStore::default());
        let app = AppCore::open_with_secrets(paths, Clock::System, secrets)
            .await
            .unwrap();
        let app = Arc::new(app);
        app.links_open(true).await;
        app.login("punctual", "demo").await.unwrap();
        app
    });
    let day = |d| Date::from_jalali(1405, 7, d).unwrap();
    let note = |d| rt.block_on(desktop.store().day_note(day(d))).unwrap();
    rt.block_on(desktop.set_day_note(day(4), "جلسه")).unwrap();

    let open = json!({"dir": pd.path(), "key": "test-key", "demo": false});
    ok("open", open.clone());
    ok("set_base_url", json!({"base_url": url}));
    let who = json!({"username": "punctual", "password": "demo", "force": true});
    ok("login", who);
    ok(
        "set_day_note",
        json!({"date": "1405/07/03", "text": "نوبت دکتر"}),
    );
    let Ok(offer) = rt.block_on(desktop.pair_start()) else {
        eprintln!("not checked: this machine is on no network");
        return;
    };
    let joined = call("link_join", json!({"text": offer.url, "device": "Pixel 9"}));
    if joined["err"]["code"] == "pair_unreachable" {
        eprintln!("not checked: a firewall keeps this machine from its own address");
        return;
    }
    assert_eq!(joined["ok"]["changed"], json!([day(4)]), "{joined}");
    assert_eq!(ok("day", json!({"date": "1405/07/04"}))["note"], "جلسه");
    assert_eq!(note(3).as_deref(), Some("نوبت دکتر"));

    // Changed on both while the phone was closed in between.
    rt.block_on(desktop.set_skipped(&[day(5)], true)).unwrap();
    ok("close", json!({}));
    ok("open", open);
    ok("set_day_note", json!({"date": "1405/07/04", "text": ""}));
    let r = ok("link_sync", json!({"device": "Pixel 9"}));
    assert_eq!(r["links"][0]["problem"], Value::Null, "{r}");
    let fifth = ok("day", json!({"date": "1405/07/05"}));
    assert_eq!(fifth["day"]["skipped"], true);
    assert_eq!(note(4), None);

    let id = r["links"][0]["id"].clone();
    assert_eq!(ok("unlink", json!({"id": id}))["links"], json!([]));
    ok("close", json!({}));
}
