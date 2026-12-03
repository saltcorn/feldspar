//! **Crawlers** (TODO-web-analytics WA9.3): the user agents of search engines,
//! link previews and other robots, which are neither counted nor shown
//! alternating content.
//!
//! The one list. A server-rendered page is told the answer as
//! `request.crawler` (the Astro module's A/B tests), and a module's webhook as
//! `req.crawler` (the visits module's counting).

/// What a crawler's user agent contains, in lower case.
const MARKS: &[&str] = &[
    "crawl",
    "spider",
    "slurp",
    "preview",
    "facebookexternalhit",
    "embedly",
    "outbrain",
    "pinterest",
    "vkshare",
    "w3c_validator",
    "whatsapp",
    "lighthouse",
    "headlesschrome",
];

/// Whether `user_agent` is a crawler's. An empty one is not on the list.
pub fn is_crawler(user_agent: &str) -> bool {
    let ua = user_agent.to_ascii_lowercase();
    // `bot` only at the end of a word: `Googlebot/2.1`, but not `bottle`.
    let bot = ua.match_indices("bot").any(|(at, _)| {
        ua.as_bytes()
            .get(at + 3)
            .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
    });
    bot || MARKS.iter().any(|mark| ua.contains(mark))
}

#[cfg(test)]
mod tests {
    use super::is_crawler;

    #[test]
    fn robots_are_crawlers_and_browsers_are_not() {
        for ua in [
            "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
            "facebookexternalhit/1.1",
            "Mozilla/5.0 (Macintosh) BingPreview/1.0b",
            "Mozilla/5.0 (X11; Linux x86_64) HeadlessChrome/131.0",
            "WhatsApp/2.23",
            "somebot",
        ] {
            assert!(is_crawler(ua), "{ua}");
        }
        for ua in [
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/131.0 Safari/537.36",
            "Mozilla/5.0 (Linux; Android 14; Cubot_X) Chrome/131.0",
            "Bottle/1.0",
            "",
        ] {
            assert!(!is_crawler(ua), "{ua}");
        }
    }
}
