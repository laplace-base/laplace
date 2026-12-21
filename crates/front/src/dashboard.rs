//! The dashboard: the lapps as tiles. A tile opens the window of its lapp, or starts the backend of
//! a lapp that has no window; everything else is in its menu — the button of the tile, the right
//! mouse button or a long press.
//!
//! What the dashboard shows is its layout, a list of items: the tiles now, the widgets the user
//! places later.

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use laplace_settings::lapp::LappInfo;
use rust_i18n::t;
use wingy_hypertext::class::HEADING_M;

use crate::lapps::{self, Actions};
use crate::reply::Reply;

const GRID_ID: &str = "dashboard";

/// A thing the dashboard shows.
enum Item<'a> {
    Tile(&'a LappInfo),
}

/// What the dashboard shows and in what order: every lapp, by name.
fn layout(lapps: &[LappInfo]) -> Vec<Item<'_>> {
    lapps.iter().map(Item::Tile).collect()
}

pub async fn page(reply: &mut Reply) {
    let lapps = lapps::fetch(Some(reply)).await;
    reply.push(rsx! {
        <h2 class=HEADING_M>(t!("nav.dashboard"))</h2>
        (grid(&lapps, false))
    });
}

pub fn grid(lapps: &[LappInfo], oob: bool) -> impl Renderable + '_ {
    let items = layout(lapps);
    rsx! {
        <div id=GRID_ID class="dashboard" hx-swap-oob=[oob.then_some("true")]>
            @if items.is_empty() {
                <p>(t!("lapps.none"))</p>
            }
            @for item in &items {
                @match item {
                    Item::Tile(lapp) => { (tile(lapp)) }
                }
            }
        </div>
    }
}

fn tile(lapp: &LappInfo) -> impl Renderable + '_ {
    let actions = Actions::of(lapp);
    let enabled = lapp.user_settings.enabled();
    let menu_id = format!("tile-menu-{}", lapp.name);
    // A press opens the window, or starts a backend that has none; of a backend that runs
    // already, and of a disabled lapp, it asks nothing.
    let action = if actions.open {
        Some(lapps::action_path(&lapp.name, "open"))
    } else if actions.start {
        Some(lapps::action_path(&lapp.name, "start"))
    } else {
        None
    };
    let class = if enabled { "tile" } else { "tile tile-disabled" };
    let content = rsx! {
        (lapps::icon(lapp))
        <span class="tile-title">(lapp.title())</span>
        <span class="tile-status">(lapps::status(lapp))</span>
    };

    rsx! {
        <div class=(class) data-context-menu=(menu_id.clone())>
            @if let Some(action) = &action {
                <button type="button" class="tile-open" hx-post=(action) hx-swap="none">(content)</button>
            } @else {
                <div class="tile-open">(content)</div>
            }
            (lapps::menu(lapp, menu_id.clone()))
        </div>
    }
}
