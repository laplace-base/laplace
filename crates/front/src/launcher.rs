//! The settings of the launcher itself: its language, for now.

use hypertext::prelude::{GlobalAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use iconic::fontawesome;
use rust_i18n::t;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::class::{CLUSTER, GAP_S, GAP_XS, HEADING_M, ICON, SIZE_SMALL, STACK, START};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::color_scheme_selector::{ColorSchemeLabelSetters, ColorSchemeRadioGroup};
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::link::LinkSetters;
use wingy_hypertext::link::Target::*;

use crate::ROOT_SELECTOR;

/// The action that chooses the language; its answer is the whole launcher anew.
pub const LANG_PATH: &str = "/lang";

pub fn page() -> impl Renderable {
    let current = rust_i18n::locale();
    // Every language with its own name, whether it is the current one and the values of its request.
    let langs: Vec<_> = rust_i18n::available_locales!()
        .iter()
        .map(|lang| {
            let name = t!("lang_name", locale = lang).into_owned();
            let vals = format!(r#"{{"lang":"{lang}"}}"#);
            (lang == &*current, name, vals)
        })
        .collect();

    rsx! {
        <h2 class=HEADING_M>(t!("nav.settings"))</h2>
        <section class=(STACK, " ", GAP_S)>
            <strong>(t!("menu.language"))</strong>
            <div class=(CLUSTER, " ", GAP_XS)>
                @for (is_current, name, vals) in &langs {
                    <Button
                        class=SIZE_SMALL
                        appearance=(if *is_current { Filled } else { Outlined })
                        hx_post=LANG_PATH
                        hx_vals=(vals.clone())
                        hx_target=ROOT_SELECTOR
                        hx_swap="innerHTML"
                    >
                        (name)
                    </Button>
                }
            </div>
            <strong>(t!("settings.color_scheme"))</strong>
            <ColorSchemeRadioGroup
                label_light=(t!("settings.color_scheme_light"))
                label_dark=(t!("settings.color_scheme_dark"))
                label_auto=(t!("settings.color_scheme_auto"))
                use_icons=true
            />
        </section>
        <div>
            <Button class=SIZE_SMALL appearance=Plain href="https://github.com/laplace-base/laplace" target=Blank>
                <span class=(START, " ", ICON)>(fontawesome::brand::Github)</span>
                (t!("menu.project"))
            </Button>
        </div>
    }
}
