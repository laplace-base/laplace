//! The page of a lapp: what it is, what its backend is doing, and the decisions of the user about
//! it ([`settings`]).

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use iconic::fontawesome;
use laplace_settings::lapp::LappInfo;
use rust_i18n::t;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::class::{GAP_S, HEADING_L, ICON, SIZE_SMALL, SPLIT, START};
use wingy_hypertext::component::badge::Badge;
use wingy_hypertext::component::button::Button;
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::variant::Variant::*;

use crate::nav::{self, Page};
use crate::reply::Reply;
use crate::{CLUSTER_GAP_S, CLUSTER_GAP_XS, STACK_GAP_XL, STACK_GAP_XS, lapps, remove, settings};

const STATUS_ID: &str = "lapp-status";
const ABOUT_ID: &str = "lapp-about";

pub async fn page(name: &str, reply: &mut Reply) {
    let lapps = lapps::fetch(Some(reply)).await;
    match lapps.iter().find(|lapp| lapp.name.as_str() == name) {
        Some(lapp) => reply.push(view(lapp, &lapps)),
        None => reply.push(nav::not_found()),
    }
}

/// The head of the page: the lapp, what its backend is doing and what can be done with it. It is
/// the part of the page that changes by itself.
pub fn status(lapp: &LappInfo, oob: bool) -> impl Renderable + '_ {
    let version = &lapp.manifest_settings.application.version;
    rsx! {
        <div id=STATUS_ID class=(SPLIT, " ", GAP_S) hx-swap-oob=[oob.then_some("true")]>
            <div class=CLUSTER_GAP_S>
                (lapps::icon(lapp))
                <span class=HEADING_L>(lapp.title())</span>
                @if !version.is_empty() {
                    <span class="lapp-version">(version)</span>
                }
                (lapps::status(lapp))
            </div>
            <div class=CLUSTER_GAP_XS>(lapps::action_buttons(lapp))</div>
        </div>
    }
}

/// What the lapp is, under the head of the page: its description and its tags as they are in
/// effect — those of the user, else of the manifest — and its identity.
pub fn about(lapp: &LappInfo, oob: bool) -> impl Renderable + '_ {
    let tags = lapp.tags();

    rsx! {
        <div id=ABOUT_ID class=STACK_GAP_XS hx-swap-oob=[oob.then_some("true")]>
            @if let Some(description) = lapp.description() {
                <span class="lapp-description">(description)</span>
            }
            (identity(lapp))
            @if !tags.is_empty() {
                <div class=CLUSTER_GAP_XS>
                    @for tag in tags {
                        <Badge variant=Neutral appearance=Plain pill=true>(tag)</Badge>
                    }
                </div>
            }
        </div>
    }
}

fn view<'a>(lapp: &'a LappInfo, lapps: &'a [LappInfo]) -> impl Renderable + 'a {
    let list = Page::Lapps.path();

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
        (about(lapp, false))
        <div class=(STACK_GAP_XL, " lapp-settings")>
            (settings::sections(lapp, lapps))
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
        <div class=(CLUSTER_GAP_XS, " lapp-identity")>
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
