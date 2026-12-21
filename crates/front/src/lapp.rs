//! The page of a lapp: what it is, what its backend is doing, and the decisions of the user about
//! it ([`settings`]).

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use iconic::fontawesome;
use laplace_settings::lapp::LappInfo;
use rust_i18n::t;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::class::{CLUSTER, GAP_L, GAP_S, GAP_XS, HEADING_L, ICON, SIZE_SMALL, SPLIT, STACK, START};
use wingy_hypertext::component::badge::Badge;
use wingy_hypertext::component::button::Button;
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::variant::Variant::*;

use crate::nav::{self, Page};
use crate::reply::Reply;
use crate::{lapps, remove, settings};

const STATUS_ID: &str = "lapp-status";

pub async fn page(name: &str, reply: &mut Reply) {
    match lapps::find(name).await {
        Some(lapp) => reply.push(view(&lapp)),
        None => reply.push(nav::not_found()),
    }
}

/// The head of the page: the lapp, what its backend is doing and what can be done with it. It is
/// the part of the page that changes by itself.
pub fn status(lapp: &LappInfo, oob: bool) -> impl Renderable + '_ {
    let version = &lapp.manifest_settings.application.version;
    rsx! {
        <div id=STATUS_ID class=(SPLIT, " ", GAP_S) hx-swap-oob=[oob.then_some("true")]>
            <div class=(CLUSTER, " ", GAP_S)>
                (lapps::icon(lapp))
                <span class=HEADING_L>(lapp.title())</span>
                @if !version.is_empty() {
                    <span class="lapp-version">(version)</span>
                }
                (lapps::status(lapp))
            </div>
            <div class=(CLUSTER, " ", GAP_XS)>(lapps::action_buttons(lapp))</div>
        </div>
    }
}

fn view(lapp: &LappInfo) -> impl Renderable + '_ {
    let manifest = &lapp.manifest_settings;
    let tags = manifest.application.tags.as_deref().unwrap_or_default();
    let list = Page::Lapps.path();
    let data_dir = lapp.user_settings.application.data_dir.as_ref().map_or_else(
        || t!("settings.data_dir_default").into_owned(),
        |dir| dir.display().to_string(),
    );

    rsx! {
        <div>
            <Button
                class=SIZE_SMALL
                appearance=Plain
                hx_get=(list.clone())
                hx_target=(nav::PAGE_SELECTOR)
                hx_swap="innerHTML"
                attrs=(wingy_hypertext::attrs!("data-nav" = &""))
            >
                <span class=(START, " ", ICON)>(fontawesome::solid::ArrowLeft)</span>
                (t!("lapps.title"))
            </Button>
        </div>
        (status(lapp, false))
        <div class=(STACK, " ", GAP_XS)>
            @if let Some(description) = &manifest.application.description {
                <span class="lapp-description">(description)</span>
            }
            (identity(lapp))
            @if !tags.is_empty() {
                <div class=(CLUSTER, " ", GAP_XS)>
                    @for tag in tags {
                        <Badge variant=Neutral appearance=Plain pill=true>(tag)</Badge>
                    }
                </div>
            }
        </div>
        <div class=(STACK, " ", GAP_L, " lapp-settings")>
            (settings::sections(lapp))
            <span class="lapp-settings-label">(t!("settings.data_dir", dir = data_dir))</span>
            // The dialog asks before anything is removed.
            <div>
                <Button
                    class=SIZE_SMALL
                    variant=Danger
                    appearance=Outlined
                    hx_post=(remove::info_path(&lapp.name))
                    hx_target=(remove::BODY_SELECTOR)
                    hx_swap="innerHTML"
                >
                    (t!("remove.button"))
                </Button>
            </div>
        </div>
    }
}

/// What application the lapp is: its id, and its publisher — the name of the manifest with the
/// fingerprint of the key that proves it, or a mark that nothing does.
fn identity(lapp: &LappInfo) -> impl Renderable + '_ {
    let installed = lapp.installed();
    let publisher = lapp.manifest_settings.application.publisher.as_deref();

    rsx! {
        <div class=(CLUSTER, " ", GAP_XS, " lapp-identity")>
            <span>(lapp.name.as_str())</span>
            @if let Some(id) = installed.id() {
                <span class="lapp-id">(id)</span>
            }
            @match &lapp.publisher_fingerprint {
                Some(fingerprint) => {
                    <span>
                        (t!("lapps.publisher"))
                        @if let Some(publisher) = publisher { " " (publisher) }
                        " " (&fingerprint[..fingerprint.len().min(8)])
                    </span>
                }
                None => {
                    @if let Some(publisher) = publisher {
                        <span>(t!("lapps.publisher_unverified", name = publisher))</span>
                    }
                    <Badge variant=Warning appearance=Outlined>(t!("lapps.unsigned"))</Badge>
                }
            }
            @if installed.is_id_changed() {
                <Badge variant=Danger appearance=Outlined>(t!("lapps.id_changed"))</Badge>
            }
        </div>
    }
}
