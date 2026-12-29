//! The local web server of `mrq render --serve`: the rendered page at `/`, the files it
//! refers to next to it, and an event stream that tells the page to reload.
//!
//! It listens on 127.0.0.1 only. A web site could still reach it through the browser, by
//! pointing its own host name there (DNS rebinding), so requests for any other `Host` are
//! refused. Files are served from one directory; symlinks that lead out of it are not
//! followed.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// The event stream the page listens to, `?v=` the version it shows.
const EVENTS: &str = "/_mrq/events";

/// The longest request head that is read.
const MAX_HEAD: u64 = 64 * 1024;

/// How long a client may take to send its request or to accept a write.
const TIMEOUT: Duration = Duration::from_secs(10);

/// How often a quiet event stream is written to, to notice that the page is gone.
const HEARTBEAT: Duration = Duration::from_secs(15);

/// A running server; it serves until the process ends.
pub struct Server {
    shared: Arc<Shared>,
    port: u16,
}

struct Shared {
    page: Mutex<Page>,
    changed: Condvar,
    /// The canonical directory files are served from.
    root: PathBuf,
}

#[derive(Clone)]
struct Page {
    version: u64,
    html: Arc<str>,
}

impl Shared {
    fn page(&self) -> MutexGuard<'_, Page> {
        self.page.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Server {
    /// Serves `html`, and the files in `root`, on a free port.
    pub fn start(html: String, root: &Path) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            page: Mutex::new(Page {
                version: 1,
                html: html.into(),
            }),
            changed: Condvar::new(),
            root: root.canonicalize()?,
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let state = Arc::clone(&shared);
        thread::Builder::new().spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    // Out of file descriptors, say: do not spin until some are free.
                    thread::sleep(Duration::from_millis(50));
                    continue;
                };
                let state = Arc::clone(&state);
                // An error is the client's: it went away or was too slow.
                let _ = thread::Builder::new().spawn(move || handle(&stream, &state, port));
            }
        })?;
        Ok(Self { shared, port })
    }

    /// The address of the page.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    /// Replaces the page and reloads it in every browser that shows it.
    pub fn update(&self, html: String) {
        let mut page = self.shared.page();
        page.version += 1;
        page.html = html.into();
        drop(page);
        self.shared.changed.notify_all();
    }
}

/// Answers the one request of a connection.
fn handle(stream: &TcpStream, shared: &Shared, port: u16) -> io::Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let Some(request) = Request::read(BufReader::new(stream.take(MAX_HEAD)))? else {
        return respond(stream, "400 Bad Request", TEXT, b"bad request\n");
    };
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !hosts.contains(&request.host) {
        return respond(stream, "403 Forbidden", TEXT, b"unknown host\n");
    }
    if request.method != "GET" {
        return respond(stream, "405 Method Not Allowed", TEXT, b"only GET\n");
    }
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((&request.target, ""));
    match path {
        "/" => {
            let page = shared.page().clone();
            let html = with_reload(&page.html, page.version);
            respond(stream, "200 OK", HTML, html.as_bytes())
        }
        EVENTS => {
            let shown = query.strip_prefix("v=").and_then(|v| v.parse().ok());
            events(stream, shared, shown.unwrap_or(0))
        }
        _ => match file(&shared.root, path).and_then(|path| Some((fs::read(&path).ok()?, path))) {
            Some((bytes, path)) => respond(stream, "200 OK", content_type(&path, &bytes), &bytes),
            None => respond(stream, "404 Not Found", TEXT, b"not found\n"),
        },
    }
}

/// The parts of a request that matter.
struct Request {
    method: String,
    target: String,
    /// Lowercase; empty if there is none.
    host: String,
}

impl Request {
    /// Reads a request head; `None` if it is malformed, cut off or too long.
    fn read(mut reader: impl BufRead) -> io::Result<Option<Self>> {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let mut words = line.split_whitespace().map(str::to_owned);
        let (Some(method), Some(target)) = (words.next(), words.next()) else {
            return Ok(None);
        };
        let mut host = String::new();
        loop {
            line.clear();
            reader.read_line(&mut line)?;
            if !line.ends_with('\n') {
                return Ok(None);
            }
            let header = line.trim_end();
            if header.is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("host")
            {
                host = value.trim().to_ascii_lowercase();
            }
        }
        Ok(Some(Self {
            method,
            target,
            host,
        }))
    }
}

const HTML: &str = "text/html; charset=utf-8";
const TEXT: &str = "text/plain; charset=utf-8";

fn respond(mut stream: &TcpStream, status: &str, kind: &str, body: &[u8]) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\n\
         Content-Type: {kind}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Cross-Origin-Resource-Policy: same-origin\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

/// Sends an event for each version of the page other than the one `shown`, at once if
/// there already is one, until the page is gone.
fn events(mut stream: &TcpStream, shared: &Shared, mut shown: u64) -> io::Result<()> {
    stream.write_all(
        b"HTTP/1.1 200 OK\r\n\
          Content-Type: text/event-stream\r\n\
          Cache-Control: no-store\r\n\
          Cross-Origin-Resource-Policy: same-origin\r\n\
          Connection: close\r\n\r\n",
    )?;
    loop {
        let (page, _) = shared
            .changed
            .wait_timeout_while(shared.page(), HEARTBEAT, |page| page.version == shown)
            .unwrap_or_else(PoisonError::into_inner);
        let version = page.version;
        // Not held while writing, which can block.
        drop(page);
        if version == shown {
            stream.write_all(b":\n\n")?;
        } else {
            shown = version;
            write!(stream, "data: {version}\n\n")?;
        }
    }
}

/// `html` with the script that reloads it once there is another version.
fn with_reload(html: &str, version: u64) -> String {
    let at = html.rfind("</body>").unwrap_or(html.len());
    let mut page = String::with_capacity(html.len() + 128);
    page.push_str(&html[..at]);
    let _ = writeln!(
        page,
        "<script>new EventSource(\"{EVENTS}?v={version}\").onmessage = () => location.reload();</script>"
    );
    page.push_str(&html[at..]);
    page
}

/// The file in the canonical directory `root` that the URL path `path` names, if it is
/// one, also after following symlinks.
fn file(root: &Path, path: &str) -> Option<PathBuf> {
    let path = decode(path.strip_prefix('/')?)?;
    let file = root.join(path).canonicalize().ok()?;
    // Only regular files: reading a pipe would block.
    (file.starts_with(root) && file.is_file()).then_some(file)
}

/// `text` with its percent-encoding undone; `None` if that is not UTF-8.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        if *first == b'%'
            && let [high, low, tail @ ..] = tail
            && let (Some(high), Some(low)) = (hex(*high), hex(*low))
        {
            bytes.push(high << 4 | low);
            rest = tail;
        } else {
            bytes.push(*first);
        }
    }
    String::from_utf8(bytes).ok()
}

fn hex(digit: u8) -> Option<u8> {
    let value = char::from(digit).to_digit(16)?;
    u8::try_from(value).ok()
}

/// The media type by extension; other files are shown as text if they are UTF-8.
fn content_type(path: &Path, bytes: &[u8]) -> &'static str {
    let ext = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase());
    match ext.as_deref().unwrap_or_default() {
        "html" | "htm" => HTML,
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "apng" => "image/apng",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ if std::str::from_utf8(bytes).is_ok() => TEXT,
        _ => "application/octet-stream",
    }
}

/// The deepest directory that all of `files` are in, by name as links are rebased:
/// `..` is folded, symlinks are kept. `None` if that is only the file system's root, or
/// there is none.
pub fn common_dir<'a>(files: impl IntoIterator<Item = &'a Path>) -> io::Result<Option<PathBuf>> {
    let mut common: Option<PathBuf> = None;
    for file in files {
        let mut dir = PathBuf::new();
        for component in std::path::absolute(file)?.components() {
            match component {
                Component::ParentDir => {
                    dir.pop();
                }
                other => dir.push(other),
            }
        }
        dir.pop();
        common = Some(match common {
            Some(common) => common
                .components()
                .zip(dir.components())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a)
                .collect(),
            None => dir,
        });
    }
    Ok(common.filter(|dir| dir.parent().is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "<html><body>\n<p>one</p>\n</body></html>\n";

    fn send(server: &Server, method: &str, target: &str, host: &str) -> TcpStream {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, server.port)).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        write!(stream, "{method} {target} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        stream
    }

    /// The response to a GET, head and body.
    fn get(server: &Server, target: &str) -> String {
        let host = format!("127.0.0.1:{}", server.port);
        let mut response = String::new();
        send(server, "GET", target, &host)
            .read_to_string(&mut response)
            .unwrap();
        response
    }

    #[test]
    fn serves_the_page_and_files_of_the_directory_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("docs");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(dir.path().join("secret.txt"), "secret").unwrap();
        fs::write(root.join("sub/a b.svg"), "<svg/>").unwrap();
        fs::write(root.join("other.md"), "# Other").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), root.join("link.txt")).unwrap();
        let server = Server::start(PAGE.to_owned(), &root).unwrap();

        let page = get(&server, "/");
        assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
        assert!(page.contains("<p>one</p>"), "{page}");
        assert!(page.contains("/_mrq/events?v=1"), "{page}");

        let svg = get(&server, "/sub/a%20b.svg?x=1");
        assert!(svg.contains("Content-Type: image/svg+xml"), "{svg}");
        assert!(svg.ends_with("<svg/>"), "{svg}");
        assert!(get(&server, "/other.md").contains("Content-Type: text/plain"));

        for outside in [
            "/../secret.txt",
            "/%2e%2e/secret.txt",
            "/sub/..%2f..%2fsecret.txt",
            "/link.txt",
            "//etc/hosts",
            "/sub",
            "/missing.png",
        ] {
            let response = get(&server, outside);
            assert!(
                response.starts_with("HTTP/1.1 404"),
                "{outside}: {response}"
            );
        }
    }

    #[test]
    fn refuses_other_hosts_and_methods() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(PAGE.to_owned(), dir.path()).unwrap();
        let status = |method: &str, host: &str| {
            let mut line = String::new();
            BufReader::new(send(&server, method, "/", host))
                .read_line(&mut line)
                .unwrap();
            line.trim_end().to_owned()
        };
        let port = server.port;
        assert_eq!(status("GET", "evil.example"), "HTTP/1.1 403 Forbidden");
        assert_eq!(
            status("GET", &format!("evil.example:{port}")),
            "HTTP/1.1 403 Forbidden"
        );
        assert_eq!(
            status("GET", &format!("LocalHost:{port}")),
            "HTTP/1.1 200 OK"
        );
        assert_eq!(
            status("POST", &format!("localhost:{port}")),
            "HTTP/1.1 405 Method Not Allowed"
        );
    }

    #[test]
    fn an_update_is_an_event_also_for_a_page_that_missed_it() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(PAGE.to_owned(), dir.path()).unwrap();
        let host = format!("127.0.0.1:{}", server.port);
        let listen = || {
            let mut events = BufReader::new(send(&server, "GET", "/_mrq/events?v=1", &host));
            let mut line = String::new();
            while line != "\r\n" {
                line.clear();
                assert_ne!(events.read_line(&mut line).unwrap(), 0);
            }
            events
        };
        let event = |events: &mut BufReader<TcpStream>| {
            let mut line = String::new();
            events.read_line(&mut line).unwrap();
            line
        };
        let mut open = listen();
        server.update(PAGE.replace("one", "two"));
        assert_eq!(event(&mut open), "data: 2\n");
        assert_eq!(event(&mut listen()), "data: 2\n");
        let page = get(&server, "/");
        assert!(
            page.contains("<p>two</p>") && page.contains("?v=2"),
            "{page}"
        );
    }

    #[test]
    fn the_common_directory_is_the_deepest_one() {
        let dir = tempfile::tempdir().unwrap();
        let common = |files: &[&str]| {
            let files: Vec<PathBuf> = files.iter().map(|file| dir.path().join(file)).collect();
            common_dir(files.iter().map(PathBuf::as_path)).unwrap()
        };
        assert_eq!(common(&["a/b/x.md"]), Some(dir.path().join("a/b")));
        assert_eq!(
            common(&["a/b/x.md", "a/c/y.md"]),
            Some(dir.path().join("a"))
        );
        assert_eq!(common(&["a/../b/x.md"]), Some(dir.path().join("b")));
        assert_eq!(common_dir([]).unwrap(), None);
        #[cfg(unix)]
        assert_eq!(common_dir([Path::new("/x.md")]).unwrap(), None);
    }
}
