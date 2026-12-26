//! macOS: which app opens an extension, and where its icons live, asked past the Launch
//! Services icon cache.
//!
//! The lookup goes extension → UTI → default app → that app's `Info.plist`, so the icon
//! follows the current file association even right after Finder's "Get Info" → "Open
//! with" → "Change All". Drawing the pixels is `icons/platform/macos`' job: a document
//! type's own `.icns` is read here ([`load_icns_icon`]), but the app's main icon is
//! rendered by `NSWorkspace`, because a modern app keeps it in `Assets.car`, which no
//! `.icns` read sees.

use core_foundation::array::CFArray;
use core_foundation::base::TCFType;
use core_foundation::string::CFString;
use core_foundation::url::CFURL;
use core_services::{
    LSCopyApplicationURLsForBundleIdentifier, LSCopyDefaultRoleHandlerForContentType,
    UTTypeCreatePreferredIdentifierForTag, kLSRolesAll, kUTTagClassFilenameExtension,
};
use image::DynamicImage;
use plist::Value;
use std::path::{Path, PathBuf};

/// Gets the UTI (Uniform Type Identifier) for a file extension.
pub fn get_uti_for_extension(ext: &str) -> Option<CFString> {
    let tag = CFString::new(ext);

    // SAFETY: `tag` is a live CFString passed by its concrete ref; `kUTTagClassFilenameExtension` is
    // the framework-exported tag-class constant and the null conforming-UTI arg is accepted.
    // `UTTypeCreatePreferredIdentifierForTag` follows the Create rule (+1), so we null-check the
    // result and hand the single owning reference to `wrap_under_create_rule`, which releases it once
    // on drop.
    unsafe {
        let uti_ref = UTTypeCreatePreferredIdentifierForTag(
            kUTTagClassFilenameExtension,
            tag.as_concrete_TypeRef(),
            std::ptr::null(),
        );

        if uti_ref.is_null() {
            return None;
        }

        Some(CFString::wrap_under_create_rule(uti_ref))
    }
}

/// Gets the default application bundle ID for a content type (UTI).
fn get_default_app_bundle_id(uti: &CFString) -> Option<CFString> {
    // SAFETY: `uti` is a live CFString passed by its concrete ref; `kLSRolesAll` is the exported
    // LaunchServices role-mask constant. `LSCopyDefaultRoleHandlerForContentType` is a Copy/Create-rule
    // call (+1 on the returned bundle-id CFString), so we null-check and pass the owning reference to
    // `wrap_under_create_rule`, which releases it once on drop.
    unsafe {
        let bundle_id_ref = LSCopyDefaultRoleHandlerForContentType(uti.as_concrete_TypeRef(), kLSRolesAll);

        if bundle_id_ref.is_null() {
            return None;
        }

        Some(CFString::wrap_under_create_rule(bundle_id_ref))
    }
}

/// Gets the application URL for a bundle identifier.
fn get_app_url_for_bundle_id(bundle_id: &CFString) -> Option<PathBuf> {
    // SAFETY: `bundle_id` is a live CFString passed by its concrete ref; the null out-error pointer is
    // accepted (we don't want the error). `LSCopyApplicationURLsForBundleIdentifier` follows the
    // Create rule (+1 on the returned CFArray), so we null-check and hand the owning reference to
    // `CFArray::wrap_under_create_rule`, which releases the array once on drop; the contained CFURLs
    // are borrowed under the Get rule by `urls.get`.
    unsafe {
        let urls_ref = LSCopyApplicationURLsForBundleIdentifier(bundle_id.as_concrete_TypeRef(), std::ptr::null_mut());

        if urls_ref.is_null() {
            return None;
        }

        let urls: CFArray<CFURL> = CFArray::wrap_under_create_rule(urls_ref);

        if urls.is_empty() {
            return None;
        }

        // Get the first URL (primary app location)
        let url = urls.get(0)?;

        // Convert CFURL to PathBuf via string
        let path_str = url.get_string().to_string();
        // Remove "file://" prefix and decode URL encoding
        let path = path_str.strip_prefix("file://").unwrap_or(&path_str);
        let decoded = urlencoding::decode(path).ok()?;
        Some(PathBuf::from(decoded.into_owned()))
    }
}

/// Where the app that opens files with this extension by default lives, or `None`
/// when nothing claims it.
///
/// Asks by EXTENSION, never by a file's URL, so it never reads the file itself: on a
/// slow share that read is the very wait the caller wants to explain. The price is
/// that a per-file "Open with" override from Finder's Get Info isn't seen.
pub fn default_app_path_for_extension(ext: &str) -> Option<PathBuf> {
    let uti = get_uti_for_extension(ext)?;
    let bundle_id = get_default_app_bundle_id(&uti)?;
    get_app_url_for_bundle_id(&bundle_id)
}

/// The bundle id of the app that opens files with this extension by default, or `None` when
/// nothing claims it. Asked by extension, like [`default_app_path_for_extension`].
pub fn default_app_bundle_id_for_extension(ext: &str) -> Option<String> {
    let uti = get_uti_for_extension(ext)?;
    get_default_app_bundle_id(&uti).map(|id| id.to_string())
}

/// The `CFBundleTypeIconFile` the app's `Info.plist` names for documents of `uti`, as a
/// path inside the bundle, or `None` when the app declares no icon of its own for them.
fn document_icon_file(app_path: &Path, uti: &str) -> Option<PathBuf> {
    let plist_data = std::fs::read(app_path.join("Contents/Info.plist")).ok()?;
    let plist: Value = plist::from_bytes(&plist_data).ok()?;
    let doc_types = plist.as_dictionary()?.get("CFBundleDocumentTypes")?.as_array()?;
    let icon_name = doc_types
        .iter()
        .filter_map(Value::as_dictionary)
        .find(|doc_type| {
            doc_type
                .get("LSItemContentTypes")
                .and_then(Value::as_array)
                .is_some_and(|types| {
                    types
                        .iter()
                        .filter_map(Value::as_string)
                        .any(|t| t.eq_ignore_ascii_case(uti))
                })
        })?
        .get("CFBundleTypeIconFile")?
        .as_string()?;
    // The name may or may not carry its `.icns` suffix.
    let file_name = if icon_name.ends_with(".icns") {
        icon_name.to_string()
    } else {
        format!("{icon_name}.icns")
    };
    Some(app_path.join("Contents/Resources").join(file_name))
}

/// Loads an ICNS icon file and converts it to a DynamicImage.
/// Uses the `icns` crate which properly parses macOS icon format.
pub fn load_icns_icon(icon_path: &Path) -> Option<DynamicImage> {
    let file = std::fs::File::open(icon_path).ok()?;
    let icon_family = icns::IconFamily::read(file).ok()?;

    // Get the largest available icon (prefer 256x256 or 512x512)
    let icon_types = [
        icns::IconType::RGBA32_512x512,
        icns::IconType::RGBA32_256x256,
        icns::IconType::RGBA32_128x128,
        icns::IconType::RGBA32_64x64,
        icns::IconType::RGBA32_32x32,
    ];

    for icon_type in icon_types {
        if let Ok(icon_image) = icon_family.get_icon_with_type(icon_type) {
            // Convert icns::Image to image::DynamicImage
            let width = icon_image.width();
            let height = icon_image.height();
            let pixels = icon_image.into_data();

            if let Some(img) = image::RgbaImage::from_raw(width, height, pixels.to_vec()) {
                return Some(DynamicImage::ImageRgba8(img));
            }
        }
    }

    None
}

/// Where the default app for an extension keeps the icons Cmdr may draw for its files.
#[derive(Debug, PartialEq, Eq)]
pub struct DefaultAppIcons {
    /// The app bundle, whose own icon stands in when its documents have none.
    pub app: PathBuf,
    /// The `.icns` the app declares for this type's documents, if it declares one.
    pub document_icns: Option<PathBuf>,
}

/// The default app for `ext` and its document icon file, read from its bundle past the
/// Launch Services icon cache, or `None` when nothing claims the extension.
pub fn default_app_icons_for_extension(ext: &str) -> Option<DefaultAppIcons> {
    let uti = get_uti_for_extension(ext)?;
    let app = get_app_url_for_bundle_id(&get_default_app_bundle_id(&uti)?)?;
    let document_icns = document_icon_file(&app, &uti.to_string());
    Some(DefaultAppIcons { app, document_icns })
}

/// Whether any pixel of `image` shows. A bundle can ship a fully transparent placeholder
/// (Books' `AppIcon.icns`, its real icon in `Assets.car`), which decodes fine and would
/// otherwise get cached as the type's icon, drawing every such row blank.
pub fn has_visible_pixels(image: &DynamicImage) -> bool {
    image.to_rgba8().pixels().any(|pixel| pixel[3] > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::TestDir;
    use image::{Rgba, RgbaImage};

    /// A minimal app bundle whose `Info.plist` declares `doc_types`, each a UTI list
    /// and an optional `CFBundleTypeIconFile`.
    fn fake_bundle(dir: &TestDir, doc_types: &[(&[&str], Option<&str>)]) -> PathBuf {
        let app = dir.join("Fake.app");
        std::fs::create_dir_all(app.join("Contents/Resources")).expect("create the bundle");
        let entries: Vec<Value> = doc_types
            .iter()
            .map(|(utis, icon)| {
                let mut entry = plist::Dictionary::new();
                entry.insert(
                    "LSItemContentTypes".into(),
                    Value::Array(utis.iter().map(|u| Value::String((*u).into())).collect()),
                );
                if let Some(icon) = icon {
                    entry.insert("CFBundleTypeIconFile".into(), Value::String((*icon).into()));
                }
                Value::Dictionary(entry)
            })
            .collect();
        let mut root = plist::Dictionary::new();
        root.insert("CFBundleDocumentTypes".into(), Value::Array(entries));
        Value::Dictionary(root)
            .to_file_xml(app.join("Contents/Info.plist"))
            .expect("write Info.plist");
        app
    }

    #[test]
    fn extensions_map_to_their_system_utis() {
        let uti = |ext: &str| get_uti_for_extension(ext).map(|u| u.to_string());
        assert_eq!(uti("txt").as_deref(), Some("public.plain-text"));
        assert_eq!(uti("mp4").as_deref(), Some("public.mpeg-4"));
        assert_eq!(uti("epub").as_deref(), Some("org.idpf.epub-container"));
    }

    #[test]
    fn default_app_for_an_extension_is_an_installed_app() {
        // macOS always claims `.txt` (TextEdit ships with the OS), so this is a real answer.
        let app = default_app_path_for_extension("txt").expect("some app opens .txt");
        assert!(
            app.extension().is_some_and(|e| e == "app"),
            "not an app bundle: {app:?}"
        );
        assert!(app.exists(), "{app:?} isn't on disk");
    }

    #[test]
    fn no_default_app_for_an_extension_nothing_claims() {
        assert_eq!(default_app_path_for_extension("cmdr-no-such-extension-xyz"), None);
        assert_eq!(default_app_icons_for_extension("cmdr-no-such-extension-xyz"), None);
    }

    #[test]
    fn default_app_icons_name_the_same_app_as_the_default_app_lookup() {
        let icons = default_app_icons_for_extension("txt").expect("some app opens .txt");
        assert_eq!(Some(icons.app), default_app_path_for_extension("txt"));
    }

    #[test]
    fn a_declared_document_icon_resolves_inside_the_bundles_resources() {
        let dir = TestDir::new("macos-icons-doc-icon");
        let app = fake_bundle(
            &dir,
            &[
                (&["com.example.other"], Some("OtherIcon")),
                (&["com.example.doc", "com.example.alt"], Some("DocIcon")),
            ],
        );
        assert_eq!(
            document_icon_file(&app, "com.example.doc"),
            Some(app.join("Contents/Resources/DocIcon.icns"))
        );
        // UTIs compare case-insensitively, as Launch Services does.
        assert_eq!(
            document_icon_file(&app, "COM.EXAMPLE.ALT"),
            Some(app.join("Contents/Resources/DocIcon.icns"))
        );
    }

    #[test]
    fn a_document_icon_named_with_its_suffix_keeps_one_suffix() {
        let dir = TestDir::new("macos-icons-suffix");
        let app = fake_bundle(&dir, &[(&["com.example.doc"], Some("DocIcon.icns"))]);
        assert_eq!(
            document_icon_file(&app, "com.example.doc"),
            Some(app.join("Contents/Resources/DocIcon.icns"))
        );
    }

    /// Books' shape: it claims epubs but names no icon for them, so the app's own icon
    /// has to stand in.
    #[test]
    fn a_claimed_type_without_its_own_icon_has_no_document_icon() {
        let dir = TestDir::new("macos-icons-no-doc-icon");
        let app = fake_bundle(&dir, &[(&["com.example.doc"], None)]);
        assert_eq!(document_icon_file(&app, "com.example.doc"), None);
        assert_eq!(document_icon_file(&app, "com.example.unclaimed"), None);
    }

    #[test]
    fn a_bundle_without_a_readable_info_plist_has_no_document_icon() {
        let dir = TestDir::new("macos-icons-no-plist");
        assert_eq!(document_icon_file(&dir.join("Missing.app"), "com.example.doc"), None);
    }

    #[test]
    fn only_an_image_with_a_showing_pixel_is_visible() {
        let mut image = RgbaImage::from_pixel(4, 4, Rgba([255, 255, 255, 0]));
        assert!(!has_visible_pixels(&DynamicImage::ImageRgba8(image.clone())));
        image.put_pixel(2, 3, Rgba([0, 0, 0, 1]));
        assert!(has_visible_pixels(&DynamicImage::ImageRgba8(image)));
    }
}
