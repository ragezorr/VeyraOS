//! Read-only kernel inventory. Do not open primary/render DRM device nodes:
//! the first primary-node opener may implicitly become DRM master.
use std::{
    fs, io,
    os::unix::fs::FileTypeExt,
    path::{Path, PathBuf},
};

#[derive(Debug)]
struct Connector {
    name: String,
    status: io::Result<String>,
    enabled: io::Result<String>,
    modes: io::Result<Vec<String>>,
}

#[derive(Debug)]
struct Card {
    number: u32,
    name: String,
    node: PathBuf,
    node_kind: io::Result<bool>,
    connectors: Vec<Connector>,
}

fn card_number(name: &str) -> Option<u32> {
    let number = name.strip_prefix("card")?;
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .then(|| number.parse().ok())
        .flatten()
}

fn read_property(base: &Path, name: &str) -> io::Result<String> {
    fs::read_to_string(base.join(name)).map(|value| value.trim().to_owned())
}

fn read_modes(base: &Path) -> io::Result<Vec<String>> {
    read_property(base, "modes").map(|value| {
        let mut modes = Vec::new();
        for mode in value.lines().map(str::trim).filter(|line| !line.is_empty()) {
            // Sysfs only exposes mode names; different refresh rates can share one name.
            if !modes.iter().any(|existing| existing == mode) {
                modes.push(mode.to_owned());
            }
        }
        modes
    })
}

fn inventory(sysfs: &Path, dev: &Path) -> io::Result<Vec<Card>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(sysfs)? {
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str() {
            entries.push((name.to_owned(), entry.path()));
        }
    }
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut cards = Vec::new();
    for (name, _) in &entries {
        let Some(number) = card_number(name) else {
            continue;
        };
        let node = dev.join(name);
        let prefix = format!("{name}-");
        let connectors = entries
            .iter()
            .filter_map(|(entry, path)| {
                Some(Connector {
                    name: entry.strip_prefix(&prefix)?.to_owned(),
                    status: read_property(path, "status"),
                    enabled: read_property(path, "enabled"),
                    modes: read_modes(path),
                })
            })
            .collect();
        cards.push(Card {
            number,
            name: name.to_owned(),
            node_kind: fs::metadata(&node).map(|meta| meta.file_type().is_char_device()),
            node,
            connectors,
        });
    }
    cards.sort_unstable_by_key(|card| card.number);
    Ok(cards)
}

fn fmt_property(value: &io::Result<String>) -> String {
    match value {
        Ok(value) if !value.is_empty() => value.to_owned(),
        Ok(_) => "unknown (empty)".to_owned(),
        Err(err) => format!("unknown ({})", err.kind()),
    }
}

fn is_candidate(connector: &Connector) -> bool {
    connector.status.as_deref().is_ok_and(|v| v == "connected")
        && connector
            .modes
            .as_ref()
            .is_ok_and(|modes| !modes.is_empty())
}

fn report(sysfs: &Path, dev: &Path, mut out: impl io::Write) -> io::Result<()> {
    let cards = inventory(sysfs, dev)?;
    writeln!(out, "Veyra KMS preflight (read-only sysfs inventory)")?;
    let mut candidates = 0;
    for card in &cards {
        let node = match &card.node_kind {
            Ok(true) => "present (character device; not opened)".to_owned(),
            Ok(false) => "present, not a character device (not opened)".to_owned(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => "not visible".to_owned(),
            Err(e) => format!("metadata unavailable ({})", e.kind()),
        };
        writeln!(out, "{}: {}: {node}", card.name, card.node.display())?;
        if card.connectors.is_empty() {
            writeln!(out, "  No connector entries.")?;
        }
        for connector in &card.connectors {
            if is_candidate(connector) {
                candidates += 1;
            }
            let modes = match &connector.modes {
                Ok(modes) if modes.is_empty() => "none".to_owned(),
                Ok(modes) => modes.join(", "),
                Err(err) => format!("unknown ({})", err.kind()),
            };
            writeln!(
                out,
                "  {}: status={}; enabled={}; mode names={modes}",
                connector.name,
                fmt_property(&connector.status),
                fmt_property(&connector.enabled),
            )?;
        }
    }
    writeln!(
        out,
        "Summary: {} card(s), {candidates} connected connector(s) with advertised mode names.",
        cards.len()
    )?;
    writeln!(
        out,
        "Not verified: DRM device access, seat/VT ownership, refresh rates, preferred/current mode or modesetting."
    )
}

/// Read-only host connector names and dimensions; no refresh rates, no
/// assertion that a physical output belongs to nested Veyra, no device open.
pub(crate) fn display_inventory()->Option<veyra_ui::display_ipc::DisplayCatalog>{
    use veyra_ui::display_ipc::*;
    let cards=inventory(Path::new("/sys/class/drm"),Path::new("/dev/dri")).ok()?;
    let mut heads=Vec::new();
    for card in &cards {
        for c in &card.connectors {
            if !is_candidate(c)||heads.len()>=MAX_HEADS{continue;}
            let mut modes=Vec::new();
            for name in c.modes.as_ref().ok()?.iter().take(MAX_MODES){
                let Some((w,h))=name.split_once('x')else{continue;};
                let (Ok(width),Ok(height))=(w.parse::<u16>(),h.parse::<u16>())else{continue;};
                if width==0||height==0{continue;}
                modes.push(DisplayMode{id:(modes.len()+1)as u32,width,height,refresh_mhz:0,preferred:false});
            }
            let label=format!("{} {}",card.name,c.name);
            if label.len()>MAX_LABEL||label.chars().any(char::is_control){continue;}
            heads.push(DisplayHead{id:heads.len()as u32+1,label,primary:false,active:false,modes,current:None});
        }
    }
    if heads.is_empty(){return None;}
    let catalog=DisplayCatalog{topology:1,heads,current:None,writable:false,extended:false,layout:None};
    catalog.valid().then_some(catalog)
}
pub fn run() -> io::Result<()> {
    report(
        Path::new("/sys/class/drm"),
        Path::new("/dev/dri"),
        io::stdout().lock(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_modes_disconnection_visibility_and_numeric_card_order() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let sys = fixture.path().join("sys");
        let dev = fixture.path().join("dev");
        fs::create_dir(&sys)?;
        fs::create_dir(&dev)?;
        for name in [
            "card10",
            "card2",
            "card2-eDP-1",
            "card10-DP-1",
            "renderD128",
        ] {
            fs::create_dir(sys.join(name))?;
        }
        fs::write(dev.join("card2"), "must not read device contents")?;
        let edp = sys.join("card2-eDP-1");
        fs::write(edp.join("status"), "connected\n")?;
        fs::write(edp.join("enabled"), "enabled\n")?;
        fs::write(edp.join("modes"), "1920x1080\n1920x1080\n1280x720\n")?;
        let dp = sys.join("card10-DP-1");
        fs::write(dp.join("status"), "disconnected\n")?;
        fs::write(dp.join("modes"), "")?;

        let mut out = Vec::new();
        report(&sys, &dev, &mut out)?;
        let out = String::from_utf8(out).unwrap();
        assert!(out.find("card2:").unwrap() < out.find("card10:").unwrap());
        assert!(out.contains("not a character device (not opened)"));
        assert!(out.contains("card10:") && out.contains("not visible"));
        assert!(
            out.contains(
                "eDP-1: status=connected; enabled=enabled; mode names=1920x1080, 1280x720"
            )
        );
        assert!(
            out.contains("DP-1: status=disconnected; enabled=unknown")
                && out.contains("mode names=none")
        );
        assert!(out.contains("2 card(s), 1 connected connector(s) with advertised mode names."));
        Ok(())
    }

    #[test]
    fn empty_inventory_is_distinct_from_unavailable_sysfs() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let mut out = Vec::new();
        report(fixture.path(), fixture.path(), &mut out)?;
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("0 card(s), 0 connected connector(s)")
        );
        assert_eq!(
            inventory(&fixture.path().join("missing"), fixture.path())
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound,
        );
        Ok(())
    }
}
