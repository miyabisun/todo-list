//! The page of the real binary in a real browser, for what only a browser's engine shows:
//! where things lie and how big they are, the colours the theme resolves to, and the focus as
//! the keyboard moves it. The rest of the page is tested in happy-dom (client/src/**/*.test.ts).
//!
//! One `chrome-headless-shell` browser is shared across all tests, running up to four isolated
//! `BrowserContext`s in parallel. Read-only layout tests share one seeded server on a free port
//! with a temporary data directory; mutating tests get an isolated seeded server of their own so
//! concurrent runs never interfere. Set `CHROME_CDP_URL=ws://...` to reuse an already running
//! browser, and `SHOTS=<directory>` to save pictures of the list. `cargo test --test page --
//! <words>` runs the tests whose titles hold any of the words; `--skip <words>` leaves those out.
#![allow(clippy::unwrap_used)] // helpers outside #[test] fns
use serde_json::Value;
use std::{
    future::Future,
    pin::Pin,
    process::{Child, Command, ExitCode, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

use browser::{AGAIN, Browser, Page, TRIES, free_port};

#[path = "support/browser.rs"]
mod browser;
#[path = "support/cdp.rs"]
mod cdp;

/// Maximum number of concurrent `BrowserContext`s sharing the single browser process.
const CONCURRENCY: usize = 4;

type Run = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A test: its title, whether it mutates server data, and what it runs on the page and server.
struct Test {
    title: &'static str,
    mutates: bool,
    run: fn(Arc<Page>, Arc<Server>) -> Run,
}

macro_rules! readonly_test {
    ($title:literal, $test:ident) => {
        Test {
            title: $title,
            mutates: false,
            run: |page, server| Box::pin($test(page, server)),
        }
    };
}

macro_rules! mutating_test {
    ($title:literal, $test:ident) => {
        Test {
            title: $title,
            mutates: true,
            run: |page, server| Box::pin($test(page, server)),
        }
    };
}

/// The tests, run concurrently across isolated `BrowserContext`s (up to `CONCURRENCY`).
const TESTS: &[Test] = &[
    readonly_test!(
        "375x812: the list flows with the page in each theme",
        list_flows_375x812
    ),
    readonly_test!(
        "320x640: the list flows with the page in each theme",
        list_flows_320x640
    ),
    readonly_test!(
        "1280x720: the list flows with the page in each theme",
        list_flows_1280x720
    ),
    readonly_test!(
        "1440x900: the list flows with the page in each theme",
        list_flows_1440x900
    ),
    mutating_test!(
        "keyboard adds an item and focus stays visible",
        keyboard_adds_an_item
    ),
    mutating_test!(
        "adds an item with remind_at and displays it",
        adds_item_with_remind_at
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
        remind_at: `${day(0)}T18:00`, source: 'example-app' },
      { title: '架空の請求書を払う', url: 'https://example.com/pay', due: day(1),
        remind_at: `${day(1)}T12:00` },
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

/// Lays out the fictional items in `server` through `page`.
async fn seed(page: &Page, server: &Server) {
    page.open(&server.url("/healthz")).await;
    let statuses = page.js(SEED_JS, Value::Null).await;
    let statuses = statuses.as_array().unwrap();
    assert!(
        statuses.iter().all(|status| status == 201),
        "the items were not all added: {statuses:?}"
    );
}

// ---- the tests ----

/// What the list shows once it is there; null until then.
const LIST_JS: &str = "
    if (todo.state() !== 'success' || todo.items().length === 0) return null;
    const cards = todo.items().map((item) => item.getBoundingClientRect());
    const overdue = todo.text(/^期限切れ /);
    const reminder = todo.text('通知: 今日 18:00');
    const link = todo.one('link', /^架空の申込書を提出する/);
    return {
      firstTop: cards[0].top,
      visible: cards.filter((card) => card.top >= 48 && card.bottom <= innerHeight).length,
      documentWidth: document.documentElement.scrollWidth,
      background: getComputedStyle(document.body).backgroundColor,
      overdue: overdue && getComputedStyle(overdue).color,
      reminder: reminder && reminder.textContent,
      link: link && todo.box(link),
    };";

/// At `width` by `height` in both themes, the list fits without spilling sideways, keeps at
/// least `least` items wholly in sight under the header, and resolves the theme colours.
async fn list_flows_at(page: &Page, server: &Server, width: u32, height: u32, least: u64) {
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
        assert_eq!(
            list["reminder"], "通知: 今日 18:00",
            "{look}: reminder datetime is shown in the list"
        );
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

        // Open optional fields and verify the remind_at input fits without horizontal overflow.
        let open_form = page
            .js(
                "const details = document.querySelector('details.more');
                 details.open = true;
                 const input = document.getElementById('new-remind-at');
                 const rect = input.getBoundingClientRect();
                 return {
                   type: input.type,
                   width: rect.width,
                   right: rect.right,
                   documentWidth: document.documentElement.scrollWidth,
                 };",
                Value::Null,
            )
            .await;
        assert_eq!(
            open_form["type"], "datetime-local",
            "{look}: remind_at input must be datetime-local"
        );
        assert_eq!(
            open_form["documentWidth"], width,
            "{look}: open form spills sideways"
        );
        assert!(
            open_form["right"].as_f64().unwrap() <= f64::from(width),
            "{look}: remind_at input overflows viewport right edge"
        );
        page.shot(&format!("form-{width}-{theme}")).await;
    }
}

async fn list_flows_375x812(page: Arc<Page>, server: Arc<Server>) {
    list_flows_at(&page, &server, 375, 812, 7).await;
}

async fn list_flows_320x640(page: Arc<Page>, server: Arc<Server>) {
    list_flows_at(&page, &server, 320, 640, 4).await;
}

async fn list_flows_1280x720(page: Arc<Page>, server: Arc<Server>) {
    list_flows_at(&page, &server, 1280, 720, 6).await;
}

async fn list_flows_1440x900(page: Arc<Page>, server: Arc<Server>) {
    list_flows_at(&page, &server, 1440, 900, 7).await;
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

async fn adds_item_with_remind_at(page: Arc<Page>, server: Arc<Server>) {
    page.look("light", 375, 812).await;
    page.open(&server.url("/")).await;
    page.until(
        "the list is loaded",
        "return todo.state() === 'success';",
        Value::Null,
    )
    .await;
    page.js(
        "const details = document.querySelector('details.more');
         details.open = true;
         const title = todo.field();
         title.value = '架空の昼リマインド';
         title.dispatchEvent(new Event('input', { bubbles: true }));
         const remind = document.getElementById('new-remind-at');
         remind.value = '2027-01-15T12:00';
         remind.dispatchEvent(new Event('input', { bubbles: true }));
         todo.one('button', '追加').click();",
        Value::Null,
    )
    .await;
    page.until(
        "the new item with remind_at is listed and input cleared",
        "return todo.text('架空の昼リマインド') !== null
             && todo.text('通知: 2027/1/15 12:00') !== null
             && document.getElementById('new-remind-at').value === '';",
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
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let chosen = chosen(&args);
    let tests: Vec<&Test> = TESTS.iter().filter(|test| chosen(test.title)).collect();
    if args.iter().any(|arg| arg == "--list") {
        for test in &tests {
            println!("{}: test", test.title);
        }
        return ExitCode::SUCCESS;
    }
    println!("\nrunning {} tests", tests.len());
    if tests.is_empty() {
        return ExitCode::SUCCESS;
    }
    let began = Instant::now();
    let needs_shared = tests.iter().any(|test| !test.mutates);
    let (browser, shared_server) = tokio::join!(Browser::start(), async {
        if needs_shared {
            Some(Arc::new(Server::start().await))
        } else {
            None
        }
    });
    let browser = Arc::new(browser);
    if let Some(server) = &shared_server {
        let seeder = browser.new_page(&[]).await;
        seed(&seeder, server).await;
        seeder.close().await;
    }
    let limit = Arc::new(Semaphore::new(CONCURRENCY));

    let mut handles = Vec::with_capacity(tests.len());
    for &test in &tests {
        let shared_server = shared_server.clone();
        let browser = Arc::clone(&browser);
        let limit = Arc::clone(&limit);
        handles.push(tokio::spawn(async move {
            let _permit = limit.acquire_owned().await.unwrap();
            let page = Arc::new(browser.new_page(&[PAGE_JS]).await);
            let started = Instant::now();
            let page_for_run = Arc::clone(&page);
            let ran = tokio::spawn(async move {
                let server = if test.mutates {
                    let server = Arc::new(Server::start().await);
                    seed(&page_for_run, &server).await;
                    server
                } else {
                    let server = shared_server.unwrap();
                    page_for_run.open(&server.url("/healthz")).await;
                    server
                };
                page_for_run.look("light", 1280, 720).await;
                (test.run)(page_for_run, server).await;
            })
            .await;
            let took = started.elapsed().as_secs_f64();
            page.close().await;
            (test.title, ran, took)
        }));
    }

    let mut failed = Vec::new();
    for handle in handles {
        let (title, ran, took) = handle.await.unwrap();
        match ran {
            Ok(()) => println!("test {title} ... ok ({took:.2}s)"),
            Err(error) => {
                println!("test {title} ... FAILED: {}", said(&*error.into_panic()));
                failed.push(title);
            }
        }
    }
    drop(shared_server);
    Arc::try_unwrap(browser).ok().unwrap().close().await;
    let seconds = began.elapsed().as_secs_f64();
    let count = tests.len();
    if failed.is_empty() {
        println!("\ntest result: ok. {count} passed; 0 failed; finished in {seconds:.2}s\n");
        ExitCode::SUCCESS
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
        ExitCode::from(101)
    }
}
