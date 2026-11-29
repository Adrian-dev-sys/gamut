//! Store sign-in window (WebView2), for stores whose sign-in only works in an embedded browser. It runs as its own
//! process (`gamut.exe --signin <store>`) and prints one line: "code:<code, cookies or games list>" or "error:<why>" (nothing = closed).
use gamut_core::stores::{battlenet, ea, xbox_account, Store};
use std::io::{BufRead, Read, Write};
use std::process::{Command, Stdio};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};
use wry::{NewWindowResponse, PageLoadEvent, WebContext, WebView, WebViewBuilder};

/// Opens the window and waits for it (call from a worker thread). None = closed or cancelled.
pub fn ask(store: Store) -> anyhow::Result<Option<String>> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--signin", store.key()])
        // Kept open while waiting: the window closes itself when Gamut exits.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdin = child.stdin.take();
    let mut line = String::new();
    if let Some(out) = child.stdout.take() {
        std::io::BufReader::new(out).read_line(&mut line)?;
    }
    drop(stdin);
    // Reaped in the background: it may still be deleting its temporary profile.
    std::thread::spawn(move || child.wait());
    parse(line.trim())
}

fn parse(line: &str) -> anyhow::Result<Option<String>> {
    match line.split_once(':') {
        Some(("code", c)) if !c.is_empty() => Ok(Some(c.into())),
        Some(("error", "access_denied")) | None => Ok(None),
        Some((_, e)) => anyhow::bail!("{e}"),
    }
}

/// The store's sign-in page, for stores that have a window.
fn start(store: Store) -> Option<String> {
    match store {
        Store::Xbox => Some(xbox_account::login_url()),
        Store::Ea => Some(ea::LOGIN_URL.into()),
        Store::BattleNet => Some(battlenet::LOGIN_URL.into()),
        _ => None,
    }
}

/// What a page means: None = keep going, Ok = signed in (with Xbox's code; EA's sign-in is in its cookies).
fn result(store: Store, url: &str) -> Option<Result<String, String>> {
    match store {
        Store::Ea => ea::redirect_result(url).map(|r| r.map(|()| String::new())),
        // Its games are read on the page instead (`Msg::Read`).
        Store::BattleNet => None,
        _ => xbox_account::redirect_result(url),
    }
}

/// EA's sign-in cookies as JSON. Never call this from WebView2's own handlers: it waits for WebView2.
fn cookies(view: &WebView) -> Result<String, String> {
    let all = view.cookies_for_url(ea::COOKIE_URL).map_err(|e| format!("couldn't read the sign-in: {e}"))?;
    ea::pick_cookies(all.iter().map(|c| (c.name(), c.value(), c.domain().unwrap_or("")))).ok_or_else(|| {
        let names: Vec<String> = all.iter().map(|c| format!("{} on {}", c.name(), c.domain().unwrap_or("?"))).collect();
        format!("EA's page left no sign-in (cookies: {})", names.join(", "))
    })
}

enum Msg {
    Done(Result<String, String>),
    /// The page's address, for the title (there's no address bar).
    Page(String),
    /// Battle.net's account page loaded; true = the sign-in ends here.
    Read(bool),
    /// Gamut exited.
    Close,
}

struct App {
    store: Store,
    url: String,
    profile: std::path::PathBuf,
    proxy: EventLoopProxy<Msg>,
    done: bool,
    // Dropped in this order.
    view: Option<WebView>,
    window: Option<Window>,
    context: Option<WebContext>,
}

/// The `--signin` process. Only known sign-in pages can be opened, never a given address.
pub fn run(store: &str) {
    let Some((store, url)) = Store::from_key(store).and_then(|s| Some((s, start(s)?))) else { return };
    // Its own throwaway profile, so nothing of the sign-in stays on disk.
    let profile = std::env::temp_dir().join(format!("gamut-signin-{}", std::process::id()));
    let r = (|| -> anyhow::Result<()> {
        let events = EventLoop::<Msg>::with_user_event().build()?;
        events.set_control_flow(ControlFlow::Wait);
        let proxy = events.create_proxy();
        let close = events.create_proxy();
        std::thread::spawn(move || {
            let _ = std::io::stdin().read(&mut [0u8; 1]);
            let _ = close.send_event(Msg::Close);
            // Time to delete the profile; install.ps1 waits 15 seconds.
            std::thread::sleep(std::time::Duration::from_secs(8));
            std::process::exit(0);
        });
        let mut app = App { store, url, profile: profile.clone(), proxy, done: false, view: None, window: None, context: None };
        Ok(events.run_app(&mut app)?)
    })();
    if let Err(e) = r {
        report(&Err(format!("couldn't open the sign-in window: {e:#}")));
    }
    // Closed without a result: don't make Gamut wait for the cleanup (it only reads the first line).
    let _ = writeln!(std::io::stdout());
    // WebView2's processes hold the profile for a moment after the window closes.
    for _ in 0..20 {
        if !profile.exists() || std::fs::remove_dir_all(&profile).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

fn report(r: &Result<String, String>) {
    let line = match r {
        Ok(code) => format!("code:{code}"),
        Err(e) => format!("error:{}", e.replace(['\r', '\n'], " ")),
    };
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

impl App {
    fn open(&mut self, el: &ActiveEventLoop) -> anyhow::Result<()> {
        let size = winit::dpi::LogicalSize::new(520.0, 680.0);
        let title = format!("Sign in to {}", self.store.name());
        let window = el.create_window(Window::default_attributes().with_title(title).with_inner_size(size))?;
        let mut context = WebContext::new(Some(self.profile.clone()));
        let (nav, page, store) = (self.proxy.clone(), self.proxy.clone(), self.store);
        let view = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(&self.url)
            .with_incognito(true)
            .with_devtools(false)
            // Sees the final page before it loads (it would remove the code).
            .with_navigation_handler(move |url| match result(store, &url) {
                Some(r) => {
                    let _ = nav.send_event(Msg::Done(r));
                    false
                }
                None => url.starts_with("https://") || url == "about:blank",
            })
            // Second chance, should the navigation above not show a server redirect.
            .with_on_page_load_handler(move |event, url| {
                if let (Store::BattleNet, PageLoadEvent::Finished, Some(end)) = (store, event, battlenet::account_page(&url)) {
                    let _ = page.send_event(Msg::Read(end));
                }
                let msg = result(store, &url).map_or(Msg::Page(url), Msg::Done);
                let _ = page.send_event(msg);
            })
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .build(&window)?;
        (self.view, self.window, self.context) = (Some(view), Some(window), Some(context));
        Ok(())
    }
}

impl ApplicationHandler<Msg> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        if let Err(e) = self.open(el) {
            report(&Err(format!("couldn't open the sign-in window (is the WebView2 runtime installed?): {e:#}")));
            el.exit();
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, msg: Msg) {
        match msg {
            Msg::Done(r) if !el.exiting() && !self.done => {
                // Reading cookies runs waiting events too: only the first result counts.
                self.done = true;
                let read = || self.view.as_ref().map_or(Err("the window closed".into()), cookies);
                report(&r.and_then(|code| if self.store == Store::Ea { read() } else { Ok(code) }));
                el.exit();
            }
            Msg::Done(_) => {}
            Msg::Read(end) => {
                let (Some(view), done) = (&self.view, self.proxy.clone()) else { return };
                // Before the end, a failure only means there are more steps to go.
                let read = view.evaluate_script_with_callback(battlenet::READ_GAMES, move |r| match battlenet::pick_games(&r) {
                    Err(_) if !end => {}
                    r => _ = done.send_event(Msg::Done(r)),
                });
                if let (Err(e), true) = (read, end) {
                    let _ = self.proxy.send_event(Msg::Done(Err(format!("couldn't read the games list: {e}"))));
                }
            }
            Msg::Close => el.exit(),
            Msg::Page(url) => {
                let host = url.strip_prefix("https://").and_then(|u| u.split(['/', '?', '#']).next()).unwrap_or("");
                // "user@host" could pose as another site.
                let host = host.rsplit('@').next().unwrap_or(host);
                if let Some(w) = self.window.as_ref().filter(|_| !host.is_empty()) {
                    w.set_title(&format!("Sign in to {} ({host})", self.store.name()));
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if event == WindowEvent::CloseRequested {
            el.exit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn reads_the_result_line() {
        assert_eq!(parse("code:M.C5:x").unwrap().as_deref(), Some("M.C5:x"));
        assert_eq!(parse("").unwrap(), None);
        assert_eq!(parse("error:access_denied").unwrap(), None);
        assert!(parse("error:server_error").is_err());
    }
}
