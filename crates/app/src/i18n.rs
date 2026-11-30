//! Language of the texts generated in Rust: notification menu and tooltip, badge, key names,
//! module errors. The window's own texts are translated by Slint (`@tr`, translations/fr).

use crate::settings::Language;

/// French version of an English text generated in Rust (English is returned as is).
pub fn tr(lang: Language, en: &'static str) -> &'static str {
    if lang == Language::English {
        return en;
    }
    match en {
        // notification icon
        "Open MicGarde" => "Ouvrir MicGarde",
        "Mute mic" => "Couper le micro",
        "Unmute mic" => "Réactiver le micro",
        "Noise reduction" => "Réduction de bruit",
        "Quit" => "Quitter",
        "Install update" => "Installer la mise à jour",
        "live" => "en direct",
        "muted" => "coupé",
        "not found" => "introuvable",
        "No mic" => "Aucun micro",
        // on-screen badge
        "MUTED" => "MICRO COUPÉ",
        "LIVE" => "EN DIRECT",
        // key names
        "SHIFT" => "MAJ",
        "SPACE" => "ESPACE",
        "CAPS LOCK" => "VERR. MAJ",
        "SCROLL LOCK" => "ARRÊT DÉFIL",
        "INS" => "INSER",
        "HOME" => "DÉBUT",
        "END" => "FIN",
        "PG UP" => "PG PRÉC",
        "PG DN" => "PG SUIV",
        "MOUSE 4" => "SOURIS 4",
        "MOUSE 5" => "SOURIS 5",
        "MIDDLE CLICK" => "CLIC MOLETTE",
        "KEY" => "TOUCHE",
        // module errors
        "permission denied" => "autorisation refusée",
        "error code" => "code d'erreur",
        "see the log" => "voir le journal",
        _ => en,
    }
}

/// Module installation error for the UI, with the known cases translated.
pub fn module_error(lang: Language, raw: &str) -> String {
    if raw == crate::elevate::PERMISSION_DENIED {
        return tr(lang, "permission denied").to_string();
    }
    if let Some(code) = raw.strip_prefix(crate::elevate::FAILED_PREFIX).and_then(|rest| rest.split(')').next()) {
        return format!("{} {code} ({})", tr(lang, "error code"), tr(lang, "see the log"));
    }
    raw.to_string()
}
