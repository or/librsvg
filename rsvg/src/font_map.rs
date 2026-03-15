//! Font map setup for rsvg-convert.
//!
//! This module provides a way to configure which fonts are available during
//! rendering, by controlling the fontconfig/Pango font map.  This mirrors the
//! mechanism used by the test suite (in `test_utils`), exposed for end-user use
//! via the `--skip-system-fonts` and `--use-fonts-dir` CLI options.
//!
//! On platforms where fontconfig and pangoft2 are available (Linux, macOS with
//! Homebrew), this creates a custom fontconfig config and points Pango's FreeType
//! font map at it.  On Windows (where fontconfig is not available), this is a
//! no-op.

use std::path::Path;

/// Error type for font map setup failures.
#[derive(Debug)]
pub struct FontMapSetupError(pub String);

impl std::fmt::Display for FontMapSetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for FontMapSetupError {}

/// Sets up the global Pango font map according to the given font options.
///
/// - If `skip_system_fonts` is `true`, system fonts will not be loaded.
/// - Each path in `fonts_dirs` will be scanned for fonts and added to the map.
///
/// If both arguments are at their defaults (`false` and empty slice), this
/// function is a no-op and the system's default font map is used.
///
/// This must be called before any rendering takes place.
pub fn setup_font_map(
    skip_system_fonts: bool,
    fonts_dirs: &[&Path],
) -> Result<(), FontMapSetupError> {
    setup_font_map_impl(skip_system_fonts, fonts_dirs)
}

// Platform implementation: any platform where fontconfig + pangoft2 are available
// (Linux, macOS with Homebrew, etc.).  The system-deps build script sets these
// cfg flags when the libraries are found via pkg-config.
#[cfg(all(system_deps_have_fontconfig, system_deps_have_pangoft2))]
fn setup_font_map_impl(
    skip_system_fonts: bool,
    fonts_dirs: &[&Path],
) -> Result<(), FontMapSetupError> {
    use glib::prelude::*;
    use glib::translate::*;
    use std::ffi::CString;

    if !skip_system_fonts && fonts_dirs.is_empty() {
        return Ok(());
    }

    unsafe extern "C" {
        fn pango_fc_font_map_set_config(
            font_map: *mut libc::c_void,
            config: *mut fontconfig_sys::FcConfig,
        );

        // Not yet bound in yeslogic-fontconfig-sys.
        fn FcConfigParseAndLoadFromMemory(
            config: *mut fontconfig_sys::FcConfig,
            buffer: *const libc::c_char,
            complain: fontconfig_sys::FcBool,
        ) -> fontconfig_sys::FcBool;
    }

    // A minimal fontconfig XML fragment that only sets the standard per-user
    // XDG cache directory.  This prevents "No writable cache directories"
    // warnings when we construct a custom FcConfig that doesn't inherit the
    // full system configuration.  The `prefix="xdg"` attribute makes fontconfig
    // resolve "fontconfig" relative to $XDG_CACHE_HOME (usually ~/.cache).
    const CACHE_DIR_XML: &[u8] = b"\
<?xml version=\"1.0\"?>\n\
<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
<fontconfig>\n\
  <cachedir prefix=\"xdg\">fontconfig</cachedir>\n\
</fontconfig>\n\0";

    unsafe {
        let config = fontconfig_sys::FcConfigCreate();
        if config.is_null() {
            return Err(FontMapSetupError(
                "Could not create a fontconfig configuration".to_string(),
            ));
        }

        // Always inject a cache-dir entry first so fontconfig has somewhere to
        // write its cache regardless of what other configuration we load.
        FcConfigParseAndLoadFromMemory(config, CACHE_DIR_XML.as_ptr().cast(), 0);

        if !skip_system_fonts {
            // Load the default system fontconfig files so system fonts and
            // font-matching rules remain available.
            // FcConfigParseAndLoad with a NULL file pointer loads the default
            // system configuration.
            if fontconfig_sys::FcConfigParseAndLoad(config, std::ptr::null(), 1) == 0 {
                fontconfig_sys::FcConfigDestroy(config);
                return Err(FontMapSetupError(
                    "Could not load the default fontconfig configuration".to_string(),
                ));
            }
        }

        for dir in fonts_dirs {
            let dir_str = dir.to_str().ok_or_else(|| {
                FontMapSetupError(format!(
                    "Font directory path is not valid UTF-8: {}",
                    dir.display()
                ))
            })?;
            let dir_cstring = CString::new(dir_str).map_err(|_| {
                FontMapSetupError(format!(
                    "Font directory path contains a null byte: {}",
                    dir.display()
                ))
            })?;

            if fontconfig_sys::FcConfigAppFontAddDir(config, dir_cstring.as_ptr().cast()) == 0 {
                fontconfig_sys::FcConfigDestroy(config);
                return Err(FontMapSetupError(format!(
                    "Could not load fonts from directory: {}",
                    dir.display()
                )));
            }
        }

        let font_map =
            pangocairo::FontMap::for_font_type(cairo::FontType::FontTypeFt).ok_or_else(|| {
                fontconfig_sys::FcConfigDestroy(config);
                FontMapSetupError("Could not get a FreeType-based Pango font map".to_string())
            })?;

        let raw_font_map: *mut pango::ffi::PangoFontMap = font_map.to_glib_none().0;
        pango_fc_font_map_set_config(raw_font_map as *mut _, config);
        fontconfig_sys::FcConfigDestroy(config);

        pangocairo::FontMap::set_default(Some(
            &font_map
                .downcast::<pangocairo::FontMap>()
                .map_err(|_| FontMapSetupError("Could not downcast font map".to_string()))?,
        ));
    }

    Ok(())
}

// Stub for platforms without fontconfig (Windows, or missing system deps)
#[cfg(not(all(system_deps_have_fontconfig, system_deps_have_pangoft2)))]
fn setup_font_map_impl(
    skip_system_fonts: bool,
    fonts_dirs: &[&Path],
) -> Result<(), FontMapSetupError> {
    if skip_system_fonts || !fonts_dirs.is_empty() {
        eprintln!(
            "rsvg-convert: --skip-system-fonts and --use-fonts-dir are not supported on this platform"
        );
    }
    Ok(())
}
