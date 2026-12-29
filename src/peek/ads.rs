//! The advertising and tracking sites Peek's pages may not reach. A short
//! list kept in Tiddy, so nothing is downloaded for it; it covers the large
//! advertising networks, not every advertisement.

/// Each entry covers the site itself and every name under it.
pub const SITES: &[&str] = &[
    "2mdn.net",
    "33across.com",
    "adcolony.com",
    "adform.net",
    "adnxs.com",
    "adroll.com",
    "ads-twitter.com",
    "adsafeprotected.com",
    "adsrvr.org",
    "adsymptotic.com",
    "advertising.com",
    "agkn.com",
    "amazon-adsystem.com",
    "applovin.com",
    "bidswitch.net",
    "bluekai.com",
    "casalemedia.com",
    "chartbeat.com",
    "chartbeat.net",
    "clarity.ms",
    "connatix.com",
    "contextweb.com",
    "criteo.com",
    "criteo.net",
    "crwdcntrl.net",
    "demdex.net",
    "doubleclick.net",
    "doubleverify.com",
    "exelator.com",
    "exponential.com",
    "ezoic.net",
    "flashtalking.com",
    "fwmrm.net",
    "google-analytics.com",
    "googleadservices.com",
    "googlesyndication.com",
    "googletagmanager.com",
    "googletagservices.com",
    "gumgum.com",
    "hotjar.com",
    "id5-sync.com",
    "indexww.com",
    "infolinks.com",
    "inmobi.com",
    "innovid.com",
    "krxd.net",
    "lijit.com",
    "liveintent.com",
    "mathtag.com",
    "media.net",
    "mgid.com",
    "moatads.com",
    "nr-data.net",
    "omnitagjs.com",
    "openx.net",
    "outbrain.com",
    "popads.net",
    "propellerads.com",
    "pubmatic.com",
    "quantcount.com",
    "quantserve.com",
    "revcontent.com",
    "rlcdn.com",
    "rubiconproject.com",
    "scorecardresearch.com",
    "seedtag.com",
    "sharethrough.com",
    "simpli.fi",
    "smartadserver.com",
    "sonobi.com",
    "sovrn.com",
    "spotxchange.com",
    "springserve.com",
    "taboola.com",
    "tapad.com",
    "teads.tv",
    "tremorhub.com",
    "triplelift.com",
    "turn.com",
    "undertone.com",
    "yieldmo.com",
    "zedo.com",
];

/// Hides the places left empty by advertisements that did not load.
pub const HIDE_EMPTY_PLACES: &str = r#"(() => {
  const add = () => {
    const root = document.head || document.documentElement;
    if (!root) return false;
    const style = document.createElement("style");
    style.textContent = 'ins.adsbygoogle,[id^="google_ads_iframe"],[id^="div-gpt-ad"],[id^="taboola-"],.OUTBRAIN{display:none!important}';
    root.appendChild(style);
    return true;
  };
  if (!add()) document.addEventListener("DOMContentLoaded", add, { once: true });
})();"#;

/// The addresses the engine should ask about, as its filters are written.
pub fn filters() -> impl Iterator<Item = String> {
    SITES
        .iter()
        .flat_map(|site| [format!("*://{site}/*"), format!("*://*.{site}/*")])
}

/// The host in an address, in lower case.
fn host(address: &str) -> String {
    let rest = address.split_once("://").map_or("", |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    host.split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn is_under(host: &str, site: &str) -> bool {
    host.strip_suffix(site)
        .is_some_and(|before| before.is_empty() || before.ends_with('.'))
}

/// Whether a request for `wanted` made by `page` is refused. A site on the
/// list still works when it is the page itself.
pub fn refused(wanted: &str, page: &str) -> bool {
    let (wanted, page) = (host(wanted), host(page));
    SITES
        .iter()
        .find(|site| is_under(&wanted, site))
        .is_some_and(|site| !is_under(&page, site))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ad_sites_are_refused_with_every_name_under_them() {
        let page = "https://wiki.example/guide";
        assert!(refused("https://doubleclick.net/x", page));
        assert!(refused("https://Stats.G.DoubleClick.net:443/x?y", page));
        assert!(!refused("https://notdoubleclick.net/x", page));
        assert!(!refused("https://doubleclick.net.example/x", page));
        assert!(!refused("https://wiki.example/doubleclick.net/", page));
        // The site itself, when that is the page.
        assert!(!refused(
            "https://cdn.taboola.com/a.js",
            "https://www.taboola.com/"
        ));
        assert!(!refused("", page));
    }

    #[test]
    fn the_list_is_sorted_and_plain() {
        assert!(SITES.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(
            SITES
                .iter()
                .all(|site| site.contains('.') && !site.contains(['/', '*']))
        );
        assert_eq!(filters().count(), SITES.len() * 2);
    }
}
