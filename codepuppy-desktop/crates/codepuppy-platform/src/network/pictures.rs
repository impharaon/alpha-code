//! The file of a picture an answer names, as the released client loads it: without asking, from the web as long as
//! every address on the way begins with `https:`, or out of the address itself where that begins with `data:`
//! (`img-src` in `packages/ui-mac/src/main/renderer-security.ts`). Nothing of the user goes along: no key, no
//! cookie, and not where the picture is shown.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use codepuppy_preview::{ContentKind, kind_of_extension, picture_ending};

use super::{percent_decode, percent_decoded};
use crate::crypto::decode_base64;
use crate::network::http::{HttpExchangePort, HttpRequest, HttpUrl, HttpVerb};

/// How long the server at one address may take.
const PATIENCE: Duration = Duration::from_secs(60);
/// How many addresses lead to a picture at most, as in a browser.
const STEPS: usize = 20;
/// What is asked for. Some servers choose by it, so no kind is named that is never decoded.
const WANTED: &str = "image/webp,image/png,image/jpeg,image/gif,*/*;q=0.1";
/// What the application is called there, as its own web pages call it. Many servers of pictures give nothing to a
/// program that has no name of this kind.
const NAME: &str = concat!(
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) CodePuppy/",
    env!("CARGO_PKG_VERSION")
);

/// How many letters of a name are kept.
const LONGEST: usize = 100;

/// What the file of the picture at `address` is called, as in a browser: the last part of its path, with the ending of
/// what is in `file` whatever its address says. One without a name, like one that is written into the text, is called
/// `otherwise`.
pub fn picture_name(address: &str, file: &[u8], otherwise: &str) -> String {
    let name = own_name(address).unwrap_or_else(|| otherwise.to_owned());
    let Some(ending) = picture_ending(file) else { return name };
    let own = name.rsplit_once('.').filter(|_| kind_of_extension(&name) == Some(ContentKind::ImageMedia));
    let is_said = |own: &str| own.eq_ignore_ascii_case(ending) || (ending == "jpg" && own.eq_ignore_ascii_case("jpeg"));
    match own {
        Some((_, own)) if is_said(own) => name.clone(),
        Some((stem, _)) => format!("{stem}.{ending}"),
        None => format!("{name}.{ending}"),
    }
}

fn own_name(address: &str) -> Option<String> {
    let url = secret_address(address)?;
    let path = url.as_str().split_once("://")?.1.split('?').next()?;
    let part = path.rsplit_once('/')?.1;
    let name = percent_decode(part).unwrap_or_else(|| part.to_owned());
    let is_none = |letter: char| letter.is_control() || r#"/\:*?"<>|"#.contains(letter);
    let name: String = name.chars().take(LONGEST).collect();
    let name = name.trim_matches(|letter: char| letter == '.' || letter.is_whitespace()).replace(is_none, "_");
    Some(name).filter(|name| !name.is_empty())
}

/// Fetches the files of pictures. Blocks until one is there; not from the UI thread.
pub trait PictureFilePort: Send + Sync {
    /// The file at `address`, whatever is in it; `None` when none came.
    fn picture_file(&self, address: &str) -> Option<Vec<u8>>;
}

/// [`PictureFilePort`] over the application's own way to the web.
pub struct WebPictures {
    http: Arc<dyn HttpExchangePort>,
}

impl fmt::Debug for WebPictures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebPictures").finish_non_exhaustive()
    }
}

impl WebPictures {
    pub fn new(http: Arc<dyn HttpExchangePort>) -> Self {
        Self { http }
    }

    fn of_the_web(&self, address: &str) -> Option<Vec<u8>> {
        let mut url = secret_address(address)?;
        for _ in 0..STEPS {
            let request = HttpRequest::new(HttpVerb::Get, url.clone(), PATIENCE);
            let request = request.header("Accept", WANTED).ok()?.header("User-Agent", NAME).ok()?;
            let answer = self.http.exchange(&request).ok()?;
            match answer.status {
                200..=299 => return Some(answer.body),
                301..=303 | 307 | 308 => url = next_address(&url, answer.header("location")?)?,
                _ => return None,
            }
        }
        None
    }
}

impl PictureFilePort for WebPictures {
    fn picture_file(&self, address: &str) -> Option<Vec<u8>> {
        let (scheme, rest) = address.split_once(':')?;
        if scheme.eq_ignore_ascii_case("data") { written_out(rest) } else { self.of_the_web(address) }
    }
}

/// `address` as a server is asked for it: without what stands behind `#`, which is for the reader, and with every
/// letter written out that stands in no address. `None` for one that is not read in secret.
fn secret_address(address: &str) -> Option<HttpUrl> {
    let asked = address.split('#').next().unwrap_or_default();
    let mut written = String::with_capacity(asked.len());
    for byte in asked.bytes() {
        if byte.is_ascii_graphic() && !b"\"<>\\^`{|}".contains(&byte) {
            written.push(char::from(byte));
        } else {
            written.push_str(&format!("%{byte:02X}"));
        }
    }
    HttpUrl::parse(&written).ok().filter(HttpUrl::is_https)
}

/// Where the server at `url` sends whoever asks, when it says `location` (RFC 3986 §5.2).
fn next_address(url: &HttpUrl, location: &str) -> Option<HttpUrl> {
    let (scheme, rest) = url.as_str().split_once("://")?;
    let (host, target) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let path = target.split('?').next().unwrap_or_default();
    let is_scheme = |name: &str| {
        name.starts_with(|letter: char| letter.is_ascii_alphabetic())
            && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
    };
    let next = if location.split_once(':').is_some_and(|(name, _)| is_scheme(name)) {
        location.to_owned()
    } else if location.starts_with("//") {
        format!("{scheme}:{location}")
    } else if location.starts_with('/') {
        format!("{scheme}://{host}{location}")
    } else if location.starts_with('?') {
        format!("{scheme}://{host}{path}{location}")
    } else {
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        format!("{scheme}://{host}{folder}/{location}")
    };
    secret_address(&next)
}

/// What an address says behind `data:` (RFC 2397). Of base64 the end may be left out, as a browser lets it.
fn written_out(rest: &str) -> Option<Vec<u8>> {
    let (kind, data) = rest.split_once(',')?;
    let bytes = percent_decoded(data)?;
    if !kind.trim_end().to_ascii_lowercase().ends_with(";base64") {
        return Some(bytes);
    }
    let mut text = String::from_utf8(bytes).ok()?;
    text.retain(|letter| !letter.is_ascii_whitespace());
    while !text.len().is_multiple_of(4) {
        text.push('=');
    }
    decode_base64(&text)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use super::*;
    use crate::network::http::{HttpResponse, TransportFailure};

    /// The web of a test: what stands at an address, or where it leads. It writes down what it was asked.
    #[derive(Default)]
    struct Web {
        pages: BTreeMap<&'static str, (u16, &'static str)>,
        asked: Mutex<Vec<HttpRequest>>,
    }

    impl HttpExchangePort for Web {
        fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportFailure> {
            self.asked.lock().unwrap().push(request.clone());
            let (status, says) = self.pages.get(request.url().as_str()).ok_or(TransportFailure::Unreachable)?;
            let is_led_on = (300..400).contains(status);
            let headers = if is_led_on { vec![(String::from("Location"), says.to_string())] } else { Vec::new() };
            let body = if is_led_on { b"elsewhere".to_vec() } else { says.as_bytes().to_vec() };
            Ok(HttpResponse { status: *status, headers, body })
        }
    }

    /// What comes of `address`, and the addresses that were asked for it.
    fn of(pages: &[(&'static str, u16, &'static str)], address: &str) -> (Option<Vec<u8>>, Vec<String>) {
        let pages = pages.iter().map(|(address, status, says)| (*address, (*status, *says))).collect();
        let web = Arc::new(Web { pages, ..Web::default() });
        let file = WebPictures::new(web.clone()).picture_file(address);
        let asked = web.asked.lock().unwrap();
        for request in asked.iter() {
            let named: Vec<_> = request.headers().iter().map(|(name, _)| name.as_str()).collect();
            assert_eq!((request.verb(), named), (HttpVerb::Get, vec!["Accept", "User-Agent"]), "{request:?}");
            assert!(!request.has_bearer() && request.body_bytes().is_empty(), "{request:?}");
        }
        (file, asked.iter().map(|request| request.url().as_str().to_owned()).collect())
    }

    #[test]
    fn a_picture_is_followed_to_where_it_is() {
        let pages = [
            ("https://a.cn/one?big=1", 302, "/two/x"),
            ("https://a.cn/two/x", 301, "three.png?v=2"),
            ("https://a.cn/two/three.png?v=2", 307, "?v=3"),
            ("https://a.cn/two/three.png?v=3", 308, "//b.cn"),
            ("https://b.cn", 303, "HTTPS://c.cn/a%20b/%E5%9B%BE.png#top"),
            ("HTTPS://c.cn/a%20b/%E5%9B%BE.png", 200, "the picture"),
        ];
        let (file, asked) = of(&pages, "https://a.cn/one?big=1#page=2");
        assert_eq!(file.as_deref(), Some(&b"the picture"[..]));
        assert_eq!(asked, pages.map(|(address, ..)| address));
        // An address as people write it.
        let (file, _) =
            of(&[("https://a.cn/%E5%9B%BE%20%22a%22.png", 200, "the picture")], "https://a.cn/图 \"a\".png");
        assert!(file.is_some());
    }

    #[test]
    fn only_what_is_read_in_secret_is_asked_on_the_whole_way() {
        for elsewhere in
            ["http://a.cn/x.png", "http://127.0.0.1:80/x.png", "file:///etc/hosts", "data:,x", "//u:p@a.cn/"]
        {
            let first = "https://a.cn/one";
            assert_eq!(of(&[(first, 302, elsewhere)], first), (None, vec![first.to_owned()]), "{elsewhere}");
        }
        for address in ["http://a.cn/x.png", "http://localhost/x.png", "file:///tmp/x.png", "images/x.png", "//a.cn/x"]
        {
            assert_eq!(of(&[], address), (None, Vec::new()), "{address}");
        }
    }

    #[test]
    fn there_is_no_file_when_the_server_has_none_or_leads_in_a_circle() {
        let round = "https://a.cn/round";
        assert_eq!(of(&[(round, 404, "nothing")], round).0, None);
        assert_eq!(of(&[], round).0, None);
        let (file, asked) = of(&[(round, 302, "/round")], round);
        assert_eq!((file, asked.len()), (None, STEPS));
    }

    #[test]
    fn a_picture_is_saved_under_the_name_it_has_in_its_address() {
        let (png, jpeg) = (&b"\x89PNG\r\n\x1a\n"[..], &b"\xff\xd8\xff\xe0"[..]);
        for (address, file, name) in [
            ("https://a.cn/b/cat.png?w=200#top", png, "cat.png"),
            // The ending is that of the file, whatever the address says and the server chose; no other part is one.
            ("https://a.cn/cat.JPEG", jpeg, "cat.JPEG"),
            ("https://a.cn/cat.JPEG", png, "cat.png"),
            ("https://a.cn/cat.v2.png", jpeg, "cat.v2.jpg"),
            ("https://a.cn/show.php?id=7", jpeg, "show.php.jpg"),
            ("https://a.cn/7f3e", jpeg, "7f3e.jpg"),
            ("https://a.cn/7f3e", b"no picture", "7f3e"),
            ("https://a.cn/cat.png", b"no picture", "cat.png"),
            ("https://a.cn/%E7%8C%AB%20%2F..%3A.png", png, "\u{732b} _.._.png"),
            ("https://a.cn/猫.png", png, "猫.png"),
            ("https://a.cn/%2E%2E", png, "图片.png"),
            ("https://a.cn/", png, "图片.png"),
            ("https://a.cn", b"no picture", "图片"),
            ("data:image/png;base64,iVBORw==", png, "图片.png"),
        ] {
            assert_eq!(picture_name(address, file, "图片"), name, "{address}");
        }
        let long = format!("https://a.cn/{}.png", "x".repeat(300));
        assert_eq!(picture_name(&long, png, "图片"), format!("{}.png", "x".repeat(LONGEST)));
    }

    #[test]
    fn a_picture_in_the_address_itself_needs_no_network() {
        let known: [(&str, Option<&[u8]>); 9] = [
            ("data:image/png;base64,iVBORw==", Some(b"\x89PNG")),
            ("DATA:image/png;charset=x;BASE64,iVBORw", Some(b"\x89PNG")),
            ("data:image/png;base64,iVBO%0ARw%3D%3D", Some(b"\x89PNG")),
            ("data:image/png,%89PNG", Some(b"\x89PNG")),
            ("data:,a,b", Some(b"a,b")),
            ("data:image/png;base64,iVBORw===", None),
            ("data:image/png;base64,i!", None),
            ("data:image/png,%8", None),
            ("data:image/png", None),
        ];
        for (address, bytes) in known {
            assert_eq!(of(&[], address), (bytes.map(<[u8]>::to_vec), Vec::new()), "{address}");
        }
    }
}
