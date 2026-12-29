//! What can be installed: fixed versions that were tested together, from their official places.

use std::borrow::Cow;
use std::path::PathBuf;

/// In hexadecimal digits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checksum {
    Sha1(Cow<'static, str>),
    Sha256(Cow<'static, str>),
    Sha512(Cow<'static, str>),
}

impl Checksum {
    pub fn digits(&self) -> &str {
        match self {
            Self::Sha1(digits) | Self::Sha256(digits) | Self::Sha512(digits) => digits,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Archives with one folder that contains everything.
    Zip,
    TarGz,
    /// An installer for Windows that needs no administrator.
    Installer,
    /// The file is the part.
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartId {
    Qemu,
    LinuxDisk,
    Node,
    Playwright,
    Chromium,
    PlatformTools,
    Emulator,
    AndroidSystem,
}

impl PartId {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Qemu => "qemu",
            Self::LinuxDisk => "linux-disk",
            Self::Node => "node",
            Self::Playwright => "playwright",
            Self::Chromium => "chromium",
            Self::PlatformTools => "platform-tools",
            Self::Emulator => "emulator",
            Self::AndroidSystem => "android-system",
        }
    }

    /// Whether Google wants users to agree to its terms first.
    pub const fn needs_licence(self) -> bool {
        matches!(self, Self::PlatformTools | Self::Emulator | Self::AndroidSystem)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub id: PartId,
    /// For people.
    pub name: String,
    pub url: String,
    /// Length of the download.
    pub bytes: u64,
    /// About what it takes on the disk.
    pub unpacked: u64,
    pub checksum: Checksum,
    /// Another version replaces an installed one.
    pub version: String,
    pub form: Form,
    /// Relative to the folder of the store.
    pub place: PathBuf,
}

impl Part {
    /// Of the downloaded file.
    pub(crate) const fn ending(&self) -> &'static str {
        match self.form {
            Form::Zip => ".zip",
            Form::TarGz => ".tar.gz",
            Form::Installer => ".exe",
            Form::File => "",
        }
    }
}

/// Which files a system needs. `None` for a part that its maker does not offer for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum System {
    Windows,
    Linux,
    MacArm,
    MacIntel,
}

const fn this_system() -> Option<System> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some(System::Windows)
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(System::Linux)
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(System::MacArm)
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some(System::MacIntel)
    } else {
        None
    }
}

/// Of the Android system on virtual phones. Processors only run their own kind at a usable speed.
pub const ANDROID_API: u32 = 36;
const ANDROID: &str = "https://dl.google.com/android/repository";
const NODE: &str = "26.15.1";
const CHROMIUM: &str = "161.0.8219.4";

struct File(&'static str, u64, u64, &'static str);

fn part(id: PartId, name: &str, url: String, file: &File, form: Form, place: &str) -> Part {
    let &File(_, bytes, unpacked, digits) = file;
    let checksum = match digits.len() {
        40 => Checksum::Sha1(digits.into()),
        64 => Checksum::Sha256(digits.into()),
        _ => Checksum::Sha512(digits.into()),
    };
    let (name, version, place) = (name.to_owned(), digits.to_owned(), PathBuf::from(place));
    Part { id, name, url, bytes, unpacked, checksum, version, form, place }
}

impl Part {
    /// QEMU for Windows. Other systems have it in their own collections.
    pub fn qemu() -> Option<Self> {
        qemu(this_system()?)
    }

    /// The browser, Playwright, which controls it, and Node.js, which runs that.
    pub fn browser() -> Option<Vec<Self>> {
        Some(browser(this_system()?))
    }

    /// The emulator, a system for it, and what talks to it.
    pub fn android() -> Option<Vec<Self>> {
        Some(android(this_system()?))
    }
}

fn qemu(system: System) -> Option<Part> {
    const QEMU: File = File(
        "https://qemu.weilnetz.de/w64/2026/qemu-w64-setup-20261218.exe",
        199_224_856,
        1_200_000_000,
        "ce9e978ccf715a9cb987c7097ce7e99eb60567af771672eb215895943e89e3e0\
         fa86dafa21394cd4dcfcb9b3f796515c43daa3dd1bef8983917bcc0466a6d2c8",
    );
    (system == System::Windows)
        .then(|| part(PartId::Qemu, "QEMU", QEMU.0.to_owned(), &QEMU, Form::Installer, "qemu"))
}

fn browser(system: System) -> Vec<Part> {
    const PLAYWRIGHT: File = File(
        "https://registry.npmjs.org/playwright-core/-/playwright-core-1.66.1.tgz",
        3275857,
        15_000_000,
        "94fe5e7c097e8185a29c0c58e7bc3d366af1f38286e714f1c0d90ca7ec328041\
         555c72cb8d222856a46a5b40e02652dc4ddaf8a8e2a3ca2c8c6f7b4b1f124102",
    );
    let node = match system {
        System::Windows => File(
            "win-x64.zip",
            41_382_715,
            120_000_000,
            "d2547f11d5f9b9d227c73ae32ce7c47ea9acfdf1fe77421268909c5e0c37de1e",
        ),
        System::Linux => File(
            "linux-x64.tar.gz",
            64_168_271,
            230_000_000,
            "1866b4e5a0116e006cdffd40c32980429760613406df18fa5e8900efd0a662cd",
        ),
        System::MacArm => File(
            "darwin-arm64.tar.gz",
            58_495_756,
            220_000_000,
            "61736b6519adcc3142aba5a7cffe0763cd750f96b58a27ea4c95f109d9fe6515",
        ),
        System::MacIntel => File(
            "darwin-x64.tar.gz",
            60_010_689,
            220_000_000,
            "e03baed9ebdf74d98987bff133984d3546458ace517fe6669c6e995ff0c61a32",
        ),
    };
    let chromium = match system {
        System::Windows => File(
            "win64/chrome-win64.zip",
            332_079_351,
            700_000_000,
            "9d85b561e6bcf0e5997a7abc86ace7187acfa6aca82f7808e21434bd16044af9",
        ),
        System::Linux => File(
            "linux64/chrome-linux64.zip",
            218_035_902,
            700_000_000,
            "bab3d35844e4db61a3393fef2347fb6c8f41d2e8a5eaafb2aa87e4696684d859",
        ),
        System::MacArm => File(
            "mac-arm64/chrome-mac-arm64.zip",
            203_772_932,
            700_000_000,
            "8a19ebf4f00a0c1a45565d5bdba8d256dcdca26c1abc467515b01e0ad95a85bf",
        ),
        System::MacIntel => File(
            "mac-x64/chrome-mac-x64.zip",
            216_682_386,
            700_000_000,
            "4409170ff479014c6404d35de9bb9cee90406d3b3454dfadb5a367981fc27c5b",
        ),
    };
    let node_url = format!("https://nodejs.org/dist/v{NODE}/node-v{NODE}-{}", node.0);
    let node_form = if system == System::Windows { Form::Zip } else { Form::TarGz };
    let chromium_url = format!("https://cdn.playwright.dev/builds/cft/{CHROMIUM}/{}", chromium.0);
    vec![
        part(PartId::Node, "Node.js", node_url, &node, node_form, "node"),
        part(
            PartId::Playwright,
            "Playwright",
            PLAYWRIGHT.0.to_owned(),
            &PLAYWRIGHT,
            Form::TarGz,
            "playwright/node_modules/playwright-core",
        ),
        part(PartId::Chromium, "Chromium", chromium_url, &chromium, Form::Zip, "chromium"),
    ]
}

fn android(system: System) -> Vec<Part> {
    let tools = match system {
        System::Windows => File(
            "platform-tools_r37.0.3-win.zip",
            8_188_601,
            20_000_000,
            "7fea85bc18d0480bc81d3603952d666f49496e5a",
        ),
        System::Linux => File(
            "platform-tools_r37.0.3-linux.zip",
            9_571_024,
            25_000_000,
            "e1579b288a7ae4e9bc28dedec6a154d78b3c04ed",
        ),
        System::MacArm | System::MacIntel => File(
            "platform-tools_r37.0.3-darwin.zip",
            16_597_626,
            40_000_000,
            "d48920e2650321710b4d15d3acd9e277d59cd55b",
        ),
    };
    let emulator = match system {
        System::Windows => File(
            "emulator-windows_x64-16970787.zip",
            456_613_348,
            1_300_000_000,
            "7599293267e61ce67423f87848ff8219da09258b",
        ),
        System::Linux => File(
            "emulator-linux_x64-16970787.zip",
            350_068_887,
            1_200_000_000,
            "5f7314368fc6c05c937f6991bb4106214dc389e7",
        ),
        System::MacArm => File(
            "emulator-darwin_aarch64-16970787.zip",
            420_629_851,
            1_300_000_000,
            "3ec739595d44092e835f006d806dd380bc8d6dd7",
        ),
        System::MacIntel => File(
            "emulator-darwin_x64-16970787.zip",
            487_638_528,
            1_400_000_000,
            "8845fc2dd60325425e3013dd0ed2c50e0beb68c0",
        ),
    };
    let phone = if system == System::MacArm {
        File(
            "arm64-v8a-36_r07.zip",
            1_872_691_175,
            5_000_000_000,
            "5a99183b6d924da606260e45fd41a3eb8eca6eb7",
        )
    } else {
        File(
            "x86_64-36_r07.zip",
            1_895_447_397,
            5_000_000_000,
            "c6bf44bdcd885bb902b4ba752d111a073ad7a817",
        )
    };
    let processor = if system == System::MacArm { "arm64-v8a" } else { "x86_64" };
    let place = format!("android-sdk/system-images/android-{ANDROID_API}/google_apis/{processor}");
    vec![
        part(
            PartId::PlatformTools,
            "Android platform tools",
            format!("{ANDROID}/{}", tools.0),
            &tools,
            Form::Zip,
            "android-sdk/platform-tools",
        ),
        part(
            PartId::Emulator,
            "Android emulator",
            format!("{ANDROID}/{}", emulator.0),
            &emulator,
            Form::Zip,
            "android-sdk/emulator",
        ),
        part(
            PartId::AndroidSystem,
            "Android system",
            format!("{ANDROID}/sys-img/google_apis/{}", phone.0),
            &phone,
            Form::Zip,
            &place,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_is_described_completely() {
        for system in [System::Windows, System::Linux, System::MacArm, System::MacIntel] {
            let mut parts = [browser(system), android(system)].concat();
            parts.extend(qemu(system));
            for part in &parts {
                assert!(part.url.starts_with("https://"), "{}", part.url);
                assert!([40, 64, 128].contains(&part.checksum.digits().len()), "{}", part.name);
                assert!(part.checksum.digits().bytes().all(|b| b.is_ascii_hexdigit()));
                assert!(part.unpacked > part.bytes);
                assert!(part.url.ends_with(part.ending()) || part.url.ends_with(".tgz"));
                assert_eq!(parts.iter().filter(|p| p.place == part.place).count(), 1);
            }
        }
    }
}
