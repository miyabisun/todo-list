//! The page of the real binary in a real browser, for what only a browser's engine shows:
//! where things lie and how big they are, the colours the theme resolves to, and the focus as
//! the keyboard moves it. The rest of the page is tested in jsdom (client/src/**/*.test.ts).
//!
//! One browser and one server at a time: the tests run one after another, in the order they
//! are written. The server (the binary, with the page built into it) runs on a free port with
//! a temporary data directory, holding fictional items only; after a test that failed, the
//! next one gets a server of its own. `cargo test --test page -- <words>` runs the tests whose
//! titles hold any of the words; `--skip <words>` leaves those out; SHOTS=<directory> saves
//! pictures of the list for a person to look at.
#![allow(clippy::unwrap_used)] // helpers outside #[test] fns
use serde_json::Value;
use std::{
    future::Future,
    pin::Pin,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use browser::{AGAIN, Page, TRIES, free_port};

#[path = "support/browser.rs"]
mod browser;

type Run = Pin<Box<dyn Future<Output = ()> + Send>>;
/// A test: its title, and what it does on the page and the server.
type Test = (&'static str, fn(Arc<Page>, Arc<Server>) -> Run);

macro_rules! test {
    ($title:literal, $test:ident) => {
        ($title, |page, server| Box::pin($test(page, server)))
    };
}

/// The tests, in the order they run.
const TESTS: &[Test] = &[
    test!(
        "the list flows with the page in each width and theme",
        list_flows_with_the_page
    ),
    test!(
        "keyboard adds an item and focus stays visible",
        keyboard_adds_an_item
    ),
];

/// What every document of the page runs first: the finders of the tests.
const PAGE_JS: &str = include_str!("support/page.js");

/// The fictional items every server begins with, laid out through the page's API by the
/// browser, so that the due dates are counted in its time zone, as the page counts them.
const SEED_JS: &str = "
    const day = (offset) => {
      const day = new Date();
      day.setDate(day.getDate() + offset);
      const pad = (value) => String(value).padStart(2, '0');
      return `${day.getFullYear()}-${pad(day.getMonth() + 1)}-${pad(day.getDate())}`;
    };
    const items = [
      { title: '架空の申込書を提出する', url: 'https://example.com/apply', due: day(-2),
        source: 'example-agent', body: '控えを保存する\\n2行目のメモ' },
      { title: '架空の予約を確認する', url: 'https://example.com/reserve', due: day(0),
        source: 'example-app' },
      { title: '架空の請求書を払う', url: 'https://example.com/pay', due: day(1) },
      { title: 'L'.repeat(120), due: day(30) },
      ...Array.from({ length: 10 }, (_, i) => ({
        title: `架空の用事 ${i + 1}`,
        url: i % 2 ? `https://example.com/item/${i}` : undefined,
        source: i % 3 ? undefined : 'example-agent',
      })),
      { title: '架空の完了済み', done: true },
    ];
    const statuses = [];
    for (const item of items) {
      const answer = await fetch('/api/todos', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(item),
      });
      statuses.push(answer.status);
    }
    return statuses;";

/// The real binary on a data directory of its own.
struct Server {
    child: Child,
    base: String,
    _data: tempfile::TempDir,
}

impl Server {
    /// Starts the binary on a free port, and waits until it answers.
    async fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let http = reqwest::Client::new();
        for _ in 0..TRIES {
            let port = free_port();
            let mut child = Command::new(env!("CARGO_BIN_EXE_todo-list"))
                .env("PORT", port.to_string())
                .env("APP_DATA_DIR", data.path().join("todos"))
                .env("LOG_LEVEL", "warn")
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let base = format!("http://127.0.0.1:{port}");
            if answers(&http, &base, &mut child).await {
                return Self {
                    child,
                    base,
                    _data: data,
                };
            }
            let _ = child.wait();
        }
        panic!("the server did not start");
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Waits until the server says it is healthy. `false` when it ended instead: the port it was
/// given was taken meanwhile.
async fn answers(http: &reqwest::Client, base: &str, child: &mut Child) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(answer) = http.get(format!("{base}/healthz")).send().await {
            return answer.status().is_success();
        }
        if child.try_wait().unwrap().is_some() {
            return false;
        }
        assert!(Instant::now() < deadline, "the server did not answer");
        tokio::time::sleep(AGAIN).await;
    }
}

/// Starts a server and lays out the fictional items in it.
async fn seeded(page: &Page) -> Server {
    let server = Server::start().await;
    page.open(&server.url("/healthz")).await;
    let statuses = page.js(SEED_JS, Value::Null).await;
    let statuses = statuses.as_array().unwrap();
    assert!(
        statuses.iter().all(|status| status == 201),
        "the items were not all added: {statuses:?}"
    );
    server
}

// ---- the tests ----

/// The widths and heights of the windows the list is looked at in, and the least number of
/// items wholly in sight under the header in each.
const LOOKS: [(u32, u32, u64); 3] = [(375, 812, 7), (320, 640, 4), (1280, 720, 6)];

/// What the list shows once it is there; null until then.
const LIST_JS: &str = "
    if (todo.state() !== 'success' || todo.items().length === 0) return null;
    const cards = todo.items().map((item) => item.getBoundingClientRect());
    const overdue = todo.text(/^期限切れ /);
    const link = todo.one('link', /^架空の申込書を提出する/);
    return {
      firstTop: cards[0].top,
      visible: cards.filter((card) => card.top >= 48 && card.bottom <= innerHeight).length,
      documentWidth: document.documentElement.scrollWidth,
      background: getComputedStyle(document.body).backgroundColor,
      overdue: overdue && getComputedStyle(overdue).color,
      link: link && todo.box(link),
    };";

async fn list_flows_with_the_page(page: Arc<Page>, server: Arc<Server>) {
    for (width, height, least) in LOOKS {
        for theme in ["dark", "light"] {
            let look = format!("{width}x{height} {theme}");
            page.look(theme, width, height).await;
            page.open(&server.url("/")).await;
            let list = page
                .until(&format!("{look}: the list"), LIST_JS, Value::Null)
                .await;
            assert_eq!(
                list["documentWidth"], width,
                "{look}: the page spills sideways"
            );
            let (background, overdue) = if theme == "dark" {
                ("rgb(25, 25, 25)", "rgb(255, 107, 107)")
            } else {
                ("rgb(250, 246, 239)", "rgb(156, 43, 29)")
            };
            assert_eq!(list["background"], background, "{look}: the background");
            assert_eq!(list["overdue"], overdue, "{look}: the colour of 期限切れ");
            let first = list["firstTop"].as_f64().unwrap();
            assert!(first <= 200.0, "{look}: the first item is at {first}px");
            let visible = list["visible"].as_u64().unwrap();
            assert!(
                visible >= least,
                "{look}: {visible} items are wholly in sight, not {least}"
            );
            // a link is wide and tall enough to be tapped
            let link = list["link"].as_array().unwrap();
            let (link_width, link_height) = (link[2].as_f64().unwrap(), link[3].as_f64().unwrap());
            assert!(
                link_width > 200.0 && link_height >= 24.0,
                "{look}: a link is {link_width} by {link_height}px"
            );
            page.shot(&format!("list-{width}-{theme}")).await;
        }
    }
}

async fn keyboard_adds_an_item(page: Arc<Page>, server: Arc<Server>) {
    page.look("light", 375, 812).await;
    page.open(&server.url("/")).await;
    let focus = "const field = todo.field(); field?.focus(); \
                 return field !== null && document.activeElement === field;";
    page.until("the field has the focus", focus, Value::Null)
        .await;
    page.write("架空の電話をかける").await;
    page.key("Tab").await;
    let outline = page
        .until(
            "追加 has the focus",
            "const add = todo.one('button', '追加'); \
             return document.activeElement === add && getComputedStyle(add).outlineStyle;",
            Value::Null,
        )
        .await;
    assert_eq!(outline, "solid", "the focus on 追加 is not outlined");
    page.until("the field has the focus", focus, Value::Null)
        .await;
    page.key("Enter").await;
    page.until(
        "the item is listed and the field is empty",
        "return todo.text('架空の電話をかける') !== null && todo.field().value === '';",
        Value::Null,
    )
    .await;
}

// ---- running them ----

/// Which tests a run takes, as `cargo test` passes its words on: titles that hold any of the
/// words (all, when there are none), and none that hold a word after `--skip`; with
/// `--exact`, a word is a whole title. Other options are left alone.
fn chosen(args: &[String]) -> impl Fn(&str) -> bool {
    let mut words = Vec::new();
    let mut skipped = Vec::new();
    let mut exact = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--skip" => skipped.extend(args.next().cloned()),
            "--exact" => exact = true,
            option if option.starts_with('-') => {}
            word => words.push(word.to_owned()),
        }
    }
    move |title: &str| {
        let holds = |word: &String| {
            if exact {
                title == word
            } else {
                title.contains(word.as_str())
            }
        };
        (words.is_empty() || words.iter().any(holds)) && !skipped.iter().any(holds)
    }
}

/// What a panic said.
fn said(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|&said| said.to_owned()))
        .unwrap_or_default()
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let chosen = chosen(&args);
    let tests: Vec<&Test> = TESTS.iter().filter(|test| chosen(test.0)).collect();
    if args.iter().any(|arg| arg == "--list") {
        for (title, _) in &tests {
            println!("{title}: test");
        }
        return std::process::ExitCode::SUCCESS;
    }
    println!("\nrunning {} tests", tests.len());
    if tests.is_empty() {
        return std::process::ExitCode::SUCCESS;
    }
    let began = Instant::now();
    let page = Arc::new(Page::start(&[PAGE_JS]).await);
    let mut failed = Vec::new();
    let mut ready: Option<Arc<Server>> = None;
    for (title, test) in &tests {
        let server = if let Some(server) = &ready {
            server.clone()
        } else {
            // a server that cannot be set up fails the test it was for
            let held = page.clone();
            match tokio::spawn(async move { Arc::new(seeded(&held).await) }).await {
                Ok(server) => {
                    ready = Some(server.clone());
                    server
                }
                Err(error) => {
                    println!(
                        "test {title} ... FAILED (its server: {})",
                        said(&*error.into_panic())
                    );
                    failed.push(*title);
                    continue;
                }
            }
        };
        // each test begins on a page of no state, in a window of 1280 by 720 in the light
        page.open(&server.url("/healthz")).await;
        page.js("localStorage.clear(); sessionStorage.clear();", Value::Null)
            .await;
        page.look("light", 1280, 720).await;
        let began = Instant::now();
        let ran = tokio::spawn(test(page.clone(), server)).await;
        let took = began.elapsed().as_secs_f64();
        match ran {
            Ok(()) => println!("test {title} ... ok ({took:.2}s)"),
            Err(error) => {
                println!("test {title} ... FAILED: {}", said(&*error.into_panic()));
                failed.push(*title);
                ready = None;
            }
        }
    }
    drop(ready);
    let page = Arc::try_unwrap(page).ok().unwrap();
    page.close().await;
    let seconds = began.elapsed().as_secs_f64();
    let count = tests.len();
    if failed.is_empty() {
        println!("\ntest result: ok. {count} passed; 0 failed; finished in {seconds:.2}s\n");
        std::process::ExitCode::SUCCESS
    } else {
        println!("\nfailures:");
        for title in &failed {
            println!("    {title}");
        }
        println!(
            "\ntest result: FAILED. {} passed; {} failed; finished in {seconds:.2}s\n",
            count - failed.len(),
            failed.len()
        );
        std::process::ExitCode::from(101)
    }
}
