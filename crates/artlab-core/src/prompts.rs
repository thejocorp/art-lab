//! Prompts built from a character's look notes and the Make page presets.
//! Plain sentences; the look notes carry what the character really is
//! (a masked guard, a fox, a plant girl, an android), never a generic
//! "same skin, eyes, hair" line.

/// Look notes trimmed and ended with a full stop, or a plain fallback.
fn look_sentence(name: &str, look: Option<&str>) -> String {
    let l = look.map(str::trim).unwrap_or("");
    if l.is_empty() {
        return format!("{name} exactly as in the reference pictures.");
    }
    let l = l.trim_end_matches(['.', ' ']);
    format!("{name} is {l}. Keep every one of these details exactly as in the reference pictures.")
}

/// Step 1: a square face close-up.
pub fn face_prompt(name: &str, look: Option<&str>) -> String {
    format!(
        "Square close-up portrait of {name}'s head and face, looking at the camera. {} \
         Same head shape, same colours, same materials as the references. \
         Soft even light, sharp focus, plain neutral grey background, no text.",
        look_sentence(name, look)
    )
}

/// The three views of the body sheet.
pub const BODY_VIEWS: [&str; 3] = ["front", "side", "back"];

/// Step 3: one full-body view for the body sheet.
pub fn body_prompt(name: &str, look: Option<&str>, view: &str) -> String {
    let view_text = match view {
        "front" => "seen straight from the front, facing the camera",
        "side" => "seen exactly from the left side, in profile, facing left",
        "back" => "seen straight from behind, the back of the head and body to the camera",
        other => other,
    };
    format!(
        "Full-body character sheet view of {name}, {view_text}, standing upright in a relaxed \
         A-pose with the arms slightly away from the body, feet apart, the whole body from head \
         to feet in the frame with space above and below. {} \
         Same face and head as the first reference picture. Flat even light, no cast shadow, \
         plain light grey background, no text, no props.",
        look_sentence(name, look)
    )
}

/// The pose set of step 4.
pub const POSES: [&str; 4] = ["standing", "walking", "action", "sitting"];

/// Step 4: one pose from the main face and the body sheet.
pub fn pose_prompt(name: &str, look: Option<&str>, pose: &str) -> String {
    let pose_text = match pose {
        "standing" => "standing confidently, weight on one leg, arms relaxed, three-quarter view",
        "walking" => "walking towards the camera mid-step, natural arm swing, three-quarter view",
        "action" => "in a dynamic action pose, one arm forward, body turned, caught mid-motion",
        "sitting" => "sitting on a plain block, one knee up, hands resting, three-quarter view",
        other => other,
    };
    format!(
        "Full-body picture of {name} {pose_text}, the whole body in the frame. {} \
         Same face and head as the first reference picture, same outfit and body as the body \
         sheet references. Soft even light, plain light grey background, no text.",
        look_sentence(name, look)
    )
}

/// Make page presets: text added after the user's own words.
pub const PRESETS: [&str; 4] = ["game_item", "plant", "decoration", "print3d"];

pub fn preset_name(preset: &str) -> &'static str {
    match preset {
        "game_item" => "Game item",
        "plant" => "Plant",
        "decoration" => "Decoration",
        "print3d" => "3D-print object",
        _ => "None",
    }
}

/// The text a preset adds to the prompt; empty for no preset.
pub fn preset_text(preset: &str) -> &'static str {
    match preset {
        "game_item" => {
            "Game item icon: one single object, centred, isolated on a plain dark grey background, \
             clean readable silhouette, even studio light, slight top-down three-quarter view, \
             no hands, no text, no frame."
        }
        "plant" => {
            "One single plant, the whole plant in view including the base, isolated on a plain \
             light background, soft even daylight, sharp detail on the leaves, no pot unless named, \
             no text."
        }
        "decoration" => {
            "One decorative object for a room, centred, isolated on a plain light background, \
             soft even light, no cast shadow, product photo look, no text."
        }
        "print3d" => {
            "One clean isolated object for 3D printing, solid simple shape, centred, plain light \
             background, flat even light, no cast shadow, no transparency, no thin parts, \
             straight front view."
        }
        _ => "",
    }
}

/// The side-view line for the 3D-print preset's second picture.
pub const PRINT3D_SIDE: &str =
    "The same object seen exactly from the left side, in profile, same light and background.";

/// Joins the user's words and a preset into the final prompt.
pub fn make_prompt(words: &str, preset: &str, side_view: bool) -> String {
    let mut out = words.trim().trim_end_matches('.').to_string();
    let extra = preset_text(preset);
    if !extra.is_empty() {
        if !out.is_empty() {
            out.push_str(". ");
        }
        out.push_str(extra);
    }
    if side_view && preset == "print3d" {
        out.push(' ');
        out.push_str(PRINT3D_SIDE);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const G0TER: &str = "a fully masked armoured guard, no visible human face, both round eye \
        lenses glowing orange, dark blue and black armour, navy scarf";

    #[test]
    fn face_prompt_uses_the_look_not_skin_and_hair() {
        let p = face_prompt("G0ter", Some(G0TER));
        assert!(p.contains("G0ter is a fully masked armoured guard"));
        assert!(p.contains("both round eye lenses glowing orange"));
        assert!(!p.contains("skin"));
        assert!(!p.contains("hair"));
        assert!(p.starts_with("Square close-up portrait of G0ter's head"));
    }

    #[test]
    fn empty_look_falls_back_to_the_references() {
        let p = face_prompt("Nexer", None);
        assert!(p.contains("Nexer exactly as in the reference pictures."));
        let p = face_prompt("Nexer", Some("   "));
        assert!(p.contains("Nexer exactly as in the reference pictures."));
    }

    #[test]
    fn trailing_stop_in_the_look_is_not_doubled() {
        let p = face_prompt("Forger", Some("a fox engineer with amber eyes."));
        assert!(p.contains("Forger is a fox engineer with amber eyes. Keep"));
        assert!(!p.contains(".."));
    }

    #[test]
    fn body_views_differ_and_name_the_view() {
        let f = body_prompt("G0ter", Some(G0TER), "front");
        let s = body_prompt("G0ter", Some(G0TER), "side");
        let b = body_prompt("G0ter", Some(G0TER), "back");
        assert!(f.contains("from the front"));
        assert!(s.contains("in profile"));
        assert!(b.contains("from behind"));
        assert_ne!(f, s);
        for p in [&f, &s, &b] {
            assert!(p.contains("A-pose"));
            assert!(p.contains("navy scarf"));
        }
    }

    #[test]
    fn poses_cover_the_set() {
        for pose in POSES {
            let p = pose_prompt("Sprouter", Some("a plant girl"), pose);
            assert!(p.contains("Sprouter is a plant girl"));
            assert!(p.contains("body sheet references"));
        }
        assert!(pose_prompt("X", None, "sitting").contains("sitting on a plain block"));
    }

    #[test]
    fn make_prompt_adds_presets_and_the_side_view() {
        assert_eq!(make_prompt("  a red sword. ", "", false), "a red sword");
        let p = make_prompt("a healing potion", "game_item", false);
        assert!(p.starts_with("a healing potion. Game item icon:"));
        let p = make_prompt("a small vase", "print3d", true);
        assert!(p.contains("for 3D printing"));
        assert!(p.ends_with(PRINT3D_SIDE));
        // the side view only means something for the print preset
        assert!(!make_prompt("x", "plant", true).contains(PRINT3D_SIDE));
        assert_eq!(make_prompt("", "plant", false), preset_text("plant"));
        assert_eq!(preset_name("print3d"), "3D-print object");
        assert_eq!(preset_text("nope"), "");
    }
}
