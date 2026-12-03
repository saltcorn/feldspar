//! The **visits dashboards** (TODO-web-analytics WA6): the reports on what the
//! Visits & conversions module (`plugins/visits`) records, made in the
//! Analytics UI beside the A/B tests dashboard ([`crate::ab`]).
//!
//! [`ensure_visits`] makes, once for the whole instance, the datasets over the
//! module's tables and the dashboards over them: **traffic**, **conversions**
//! and, where the Astro module is installed too, **A/B tests**. All of an
//! instance's applications are one property, so there is one of each; the
//! application is a filter. Because the datasets are over different tables,
//! the dashboards *link* their columns ([`crate::crossfilter`]): a click on an
//! application, a day or a campaign filters every tile that has it.
//!
//! Everything is an ordinary dataset and an ordinary dashboard, found by name
//! afterwards and never changed here again: the admin may have changed it.
//!
//! **Money** is never added up across currencies: every table of it has a
//! column per currency.

use std::collections::BTreeMap;

use sc_catalog::Catalog;
use sc_dataset::{
    AggregateOp, Base, DatasetDef, DatasetId, GroupKey, JoinKey, JoinKind, JoinOp, Op, OrderKey,
    Other, SelectColumn, SelectOp, Summary, SummaryFunction, UnionOp,
};
use sc_error::{Error, Result};
use serde_json::{Value as Json, json};
use uuid::Uuid;

use crate::ab::EXPOSURES_TABLE;
use crate::card::{CardFormat, CardFunction, CardValue, Comparison, NumberStyle, StatCard};
use crate::panel::{Panel, PanelBody, check_state};
use crate::plot::{
    AggregateFn, Cell, Channel, DataRef, FieldDef, Fold, Layer, Mark, PlotSpec, Stat, TableSpec,
};
use crate::workspace::{
    Workspace, WorkspaceKind, bootstrap_workspaces, create_workspace, list_workspaces,
};

/// The key of the module's page script, as an application lists it.
pub const PAGE_SCRIPT: &str = "@feldspar/visits:v";
/// The table whose inserts the live tile follows.
pub const PAGEVIEWS_TABLE: &str = "vc_pageviews";

/// The dashboards' names.
pub const TRAFFIC: &str = "Visits: traffic";
/// The conversions dashboard's name.
pub const CONVERSIONS: &str = "Visits: conversions";
/// The A/B tests dashboard's name.
pub const EXPERIMENTS: &str = "Visits: A/B tests";

/// The dataset of page views, whose `site` an application's link filters by.
pub const PAGEVIEWS: &str = "Visits: page views";
/// The dataset of sessions.
pub const SESSIONS: &str = "Visits: sessions";
/// The dataset of daily visitors.
pub const DAILY: &str = "Visits: daily visitors";
/// The dataset of events.
pub const EVENTS: &str = "Visits: events";
/// The dataset of conversions.
pub const SALES: &str = "Visits: conversions";
/// The conversions of each session, which [`SESSIONS`] joins.
pub const SESSION_SALES: &str = "Visits: conversions per session";
/// The dataset of the funnel: a row per session, and the steps it reached.
pub const FUNNEL: &str = "Visits: funnel";
/// The dataset of deliveries to the ad platforms.
pub const DELIVERIES: &str = "Visits: deliveries";
/// The dataset of consent choices.
pub const CONSENTS: &str = "Visits: consent choices";
/// The conversions of the visitors each experiment was shown to.
pub const EXPERIMENT_SALES: &str = "Visits: A/B conversions";
/// The same, a row per visitor, which [`EXPERIMENT_VISITORS`] joins.
pub const EXPERIMENT_SALES_BY_VISITOR: &str = "Visits: A/B conversions per visitor";
/// The visitors of each experiment, and whether they converted.
pub const EXPERIMENT_VISITORS: &str = "Visits: A/B visitors";

/// Where an ad's visit came from, as the module writes it.
const ORIGIN: [&str; 7] = [
    "platform",
    "source",
    "medium",
    "campaign",
    "campaign_id",
    "adgroup_id",
    "ad_id",
];

const TRAFFIC_TEXT: &str = "All applications are counted together. **Click an application, a day, \
a country or any other value to filter the other tiles.** Click it again to let it go.\n\n- A \
*visitor* is counted by cookie where their consent allows it. Anyone else is counted anew each day.\n\
- A *session* belongs to the application it started on, and its source is its first page's.\n\
- A *bounce* is a session of one page and under 10 seconds.\n- Days are UTC.";

const CONVERSIONS_TEXT: &str = "**By last click**: each conversion is credited to the visitor's latest \
ad click still in its window. With no ad click, it is credited to the session's source. **By first \
source**: to where the visitor first came from.\n\n- *Revenue* leaves out refunds, and has a column \
per currency.\n- The *conversion rate* is the share of sessions with a conversion.\n- Set the ad ids \
beside an ad platform's spend to get the cost of a conversion.\n- The *funnel*'s steps are columns of \
the dataset *Visits: funnel*: change their formulas to choose your own.\n- Meta adds its click id to \
ordinary links too, so a Meta click with no campaign may not be an ad.";

const CONSENT_TEXT: &str = "**Tied to an ad**: *ad_click* is. *other* came without one. *no_consent* \
could not be, because advertising was not allowed. *no_visitor* could not be, because it is not known \
whose visit it was, which is also what most people who do not accept look like. **Consent choices** \
count the choices made, not the people who closed the banner without one.";

const EXPERIMENTS_TEXT: &str = "Visitors each A/B test variant was shown to, and what they bought \
within 7 days after. A refunded conversion is not counted. A sale in another application is counted \
only if the visitor has the same id there, which needs the shared visitor cookie or a shared host. A test may optimise over another period \
(its `window`). A difference over a \
few dozen visitors is usually chance. Only visitors who may be counted are here: where consent must \
be asked for, those who accepted.";

/// The dashboards, as they are now.
#[derive(Debug, Clone)]
pub struct VisitsDashboards {
    /// Traffic.
    pub traffic: Workspace,
    /// Conversions.
    pub conversions: Workspace,
    /// A/B tests, where the Astro module is installed.
    pub experiments: Option<Workspace>,
}

/// One dashboards' making at a time, so that two requests do not make two.
static MAKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Whether the module's tables are here, with the fields the datasets read.
fn installed(catalog: &Catalog) -> Result<bool> {
    for table in [
        PAGEVIEWS_TABLE,
        "vc_events",
        "vc_consents",
        "vc_conversions",
        "vc_deliveries",
    ] {
        if !catalog
            .get(table)?
            .is_some_and(|t| t.field("day").is_some())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Make the datasets and dashboards that are not there, and answer the
/// dashboards; `None` when the module is not installed. `stream` is a stream of
/// the page views' inserts, which the live tile follows.
pub async fn ensure_visits(
    catalog: &Catalog,
    stream: Option<Uuid>,
) -> Result<Option<VisitsDashboards>> {
    if !installed(catalog)? {
        return Ok(None);
    }
    let _making = MAKING.lock().await;
    sc_dataset::bootstrap_datasets(catalog).await?;
    bootstrap_workspaces(catalog).await?;
    let mut datasets = Datasets::default();
    for def in visits_datasets() {
        datasets.ensure(catalog, def).await?;
    }
    let traffic = ensure_dashboard(catalog, TRAFFIC, || traffic_state(&datasets, stream)).await?;
    let conversions =
        ensure_dashboard(catalog, CONVERSIONS, || conversions_state(&datasets)).await?;
    let experiments = if catalog.get(EXPOSURES_TABLE)?.is_some() {
        for def in experiment_datasets() {
            datasets.ensure(catalog, def).await?;
        }
        Some(ensure_dashboard(catalog, EXPERIMENTS, || experiments_state(&datasets)).await?)
    } else {
        None
    };
    Ok(Some(VisitsDashboards {
        traffic,
        conversions,
        experiments,
    }))
}

/// The conditions an application's link opens a dashboard with, as the
/// Analytics UI reads them in its address: its tiles filtered to `site`.
pub async fn site_filter(catalog: &Catalog, dashboard: &Workspace, site: &str) -> Result<Json> {
    let name = if dashboard.name == EXPERIMENTS {
        EXPERIMENT_VISITORS
    } else if dashboard.name == CONVERSIONS {
        SALES
    } else {
        PAGEVIEWS
    };
    Ok(
        match sc_dataset::load_dataset_by_name(catalog, name).await? {
            Some(def) => json!([{
                "id": "link:site", "dataset": def.id, "column": "site", "values": [site],
            }]),
            None => json!([]),
        },
    )
}

async fn ensure_dashboard(
    catalog: &Catalog,
    name: &str,
    state: impl FnOnce() -> Result<Json>,
) -> Result<Workspace> {
    if let Some(existing) = list_workspaces(catalog)
        .await?
        .into_iter()
        .find(|w| w.name == name && w.kind == WorkspaceKind::Dashboard)
    {
        return Ok(existing);
    }
    let mut workspace = Workspace::new(name, WorkspaceKind::Dashboard, None);
    workspace.state = state()?;
    check_state(workspace.kind, &workspace.state)?;
    create_workspace(catalog, &workspace).await?;
    Ok(workspace)
}

// --- the datasets ----------------------------------------------------------------

/// A dataset to make; the datasets it reads are named, since their ids are not
/// known until they are there.
struct Wanted {
    name: &'static str,
    description: &'static str,
    base: From,
    ops: Vec<Planned>,
}

/// What a dataset is based on: a table, or another dataset by its name.
enum From {
    Table(String),
    Dataset(&'static str),
}

/// An operation, or one that reads another dataset by name.
enum Planned {
    Op(Op),
    Join(&'static str, JoinKind, Vec<JoinKey>, Vec<&'static str>),
    Union(&'static str),
}

impl Wanted {
    fn over(name: &'static str, table: &str, description: &'static str) -> Wanted {
        Wanted {
            name,
            description,
            base: From::Table(table.to_owned()),
            ops: Vec::new(),
        }
    }

    fn op(mut self, op: Op) -> Wanted {
        self.ops.push(Planned::Op(op));
        self
    }

    fn calculated(self, name: &str, formula: &str) -> Wanted {
        self.op(Op::calculated(name, formula))
    }

    fn filter(self, formula: &str) -> Wanted {
        self.op(Op::filter(formula))
    }

    /// Keep `columns`; `a:b` renames `a` to `b`.
    fn select(self, columns: &[&str]) -> Wanted {
        let columns = columns
            .iter()
            .map(|c| match c.split_once(':') {
                Some((from, to)) => SelectColumn::renamed(from, to),
                None => SelectColumn::keep(*c),
            })
            .collect();
        self.op(Op::Select(SelectOp { columns }))
    }

    fn aggregate(self, by: &[&str], summaries: Vec<Summary>) -> Wanted {
        self.op(Op::Aggregate(AggregateOp {
            group_by: by.iter().map(|c| GroupKey::column(*c)).collect(),
            summaries,
        }))
    }

    fn join(
        mut self,
        with: &'static str,
        kind: JoinKind,
        on: &[(&str, &str)],
        columns: &[&'static str],
    ) -> Wanted {
        let on = on.iter().map(|(l, r)| JoinKey::new(*l, *r)).collect();
        self.ops
            .push(Planned::Join(with, kind, on, columns.to_vec()));
        self
    }

    fn union(mut self, with: &'static str) -> Wanted {
        self.ops.push(Planned::Union(with));
        self
    }
}

/// The datasets made so far, by name.
#[derive(Default)]
struct Datasets(BTreeMap<&'static str, DatasetId>);

impl Datasets {
    fn id(&self, name: &str) -> Result<DatasetId> {
        self.0
            .get(name)
            .copied()
            .ok_or_else(|| Error::invalid(format!("the dataset `{name}` was not made")))
    }

    fn data(&self, name: &str) -> Result<DataRef> {
        Ok(DataRef::Dataset {
            dataset: self.id(name)?,
        })
    }

    async fn ensure(&mut self, catalog: &Catalog, wanted: Wanted) -> Result<()> {
        if let Some(def) = sc_dataset::load_dataset_by_name(catalog, wanted.name).await? {
            self.0.insert(wanted.name, def.id);
            return Ok(());
        }
        let base = match wanted.base {
            From::Table(table) => Base::table(table),
            From::Dataset(name) => Base::Dataset {
                dataset: self.id(name)?,
            },
        };
        let mut def = DatasetDef::new(wanted.name, base);
        def.description = wanted.description.to_owned();
        for op in wanted.ops {
            let op = match op {
                Planned::Op(op) => op,
                Planned::Join(with, kind, on, columns) => Op::Join(JoinOp {
                    with: Other::Dataset {
                        dataset: self.id(with)?,
                    },
                    kind,
                    on,
                    asof: None,
                    columns: Some(columns.into_iter().map(str::to_owned).collect()),
                    suffix: "_right".to_owned(),
                }),
                Planned::Union(with) => Op::Union(UnionOp {
                    with: Other::Dataset {
                        dataset: self.id(with)?,
                    },
                    source_column: None,
                    source_labels: Vec::new(),
                }),
            };
            def = def.then(op);
        }
        sc_dataset::save_dataset(catalog, &def).await?;
        self.0.insert(wanted.name, def.id);
        Ok(())
    }
}

fn summary(name: &str, function: SummaryFunction, column: &str) -> Summary {
    Summary::of(name, function, column)
}

/// The first (or last) value of `column` by time.
fn by_time(name: &str, function: SummaryFunction, column: &str) -> Summary {
    Summary {
        order: Some(OrderKey::asc("created_at")),
        ..summary(name, function, column)
    }
}

/// The module's datasets, each after the ones it reads. What identifies a
/// person beyond the visitor's id (an address, a hash) is left out.
#[allow(clippy::too_many_lines)]
fn visits_datasets() -> Vec<Wanted> {
    let visit = [
        "site", "country", "region", "regime", "browser", "os", "device",
    ];
    let mut pageviews: Vec<&str> = visit.to_vec();
    pageviews.extend(ORIGIN);
    pageviews.extend([
        "identity",
        "session:session_id",
        "path",
        "title",
        "referrer_host",
        "entry",
        "engaged_s",
        "scroll_pct",
        "day",
        "created_at",
    ]);

    let mut sales: Vec<&str> = vec![
        "site",
        "landing_site",
        "name",
        "order_ref",
        "value",
        "revenue",
        "currency",
        "visitor",
        "session:session_id",
        "via",
        "regime",
        "attribution",
        "counted",
        "no_consent",
        "last_platform:platform",
        "last_source:source",
        "last_medium:medium",
        "last_campaign:campaign",
        "last_campaign_id:campaign_id",
        "last_adgroup_id:adgroup_id",
        "last_ad_id:ad_id",
    ];
    sales.extend([
        "first_platform",
        "first_source",
        "first_medium",
        "first_campaign",
        "first_campaign_id",
        "first_adgroup_id",
        "first_ad_id",
        "retracted_at",
        "day",
        "created_at",
        "step",
    ]);

    let mut session_columns: Vec<&str> = visit.to_vec();
    session_columns.extend(ORIGIN);
    session_columns.extend([
        "identity",
        "session:session_id",
        "path",
        "referrer_host",
        "engaged_ms",
        "day",
        "created_at",
    ]);
    let mut session_summaries: Vec<Summary> = visit
        .iter()
        .chain(&ORIGIN)
        .chain(&["identity", "day", "referrer_host"])
        .map(|c| by_time(c, SummaryFunction::First, c))
        .collect();
    session_summaries.extend([
        by_time("entry_page", SummaryFunction::First, "path"),
        by_time("exit_page", SummaryFunction::Last, "path"),
        by_time("exit_site", SummaryFunction::Last, "site"),
        summary("started_at", SummaryFunction::Min, "created_at"),
        summary("engaged_ms", SummaryFunction::Sum, "engaged_ms"),
        Summary::count("pages"),
    ]);

    let mut funnel_steps = vec![
        by_time("site", SummaryFunction::First, "site"),
        by_time("day", SummaryFunction::First, "day"),
    ];
    // The union of a session's page views, events and conversions: what only a
    // page view says is null in the others.
    funnel_steps.extend(
        ["country", "device"]
            .into_iter()
            .chain(ORIGIN)
            .map(|c| by_time(c, SummaryFunction::First, c)),
    );
    funnel_steps.extend(["at_1", "at_2", "at_3"].map(|c| summary(c, SummaryFunction::Min, c)));

    vec![
        Wanted::over(
            PAGEVIEWS,
            PAGEVIEWS_TABLE,
            "Every page view of every application.",
        )
        .calculated("engaged_s", "engaged_ms / 1000.0")
        .select(&pageviews),
        Wanted::over(
            EVENTS,
            "vc_events",
            "What pages tracked: track(), outbound links and downloads.",
        )
        .calculated("step", "\"event\"")
        .select(&[
            "site", "session:session_id", "name", "value", "currency", "path", "day", "created_at", "step",
        ]),
        Wanted::over(
            SALES,
            "vc_conversions",
            "Every conversion, with its last ad click and its visitor's first source. \
             Revenue is after refunds.",
        )
        .filter("kind === null")
        .calculated("counted", "retracted_at === null ? 1 : 0")
        .calculated(
            "revenue",
            "retracted_at !== null ? 0.0 : (restated_value ?? value)",
        )
        .calculated("no_consent", "attribution === \"no_consent\" ? 1 : 0")
        .calculated("step", "\"conversion\"")
        .select(&sales),
        Wanted::over(
            SESSION_SALES,
            "vc_conversions",
            "How many conversions each session had.",
        )
        .select(&["kind", "retracted_at", "session:session_id"])
        .filter("kind === null && retracted_at === null && session_id !== null")
        .aggregate(&["session_id"], vec![Summary::count("conversions")]),
        Wanted::over(
            SESSIONS,
            PAGEVIEWS_TABLE,
            "One row per session: where it started and came from, how long it lasted, and \
             whether it converted.",
        )
        .select(&session_columns)
        .filter("session_id !== null")
        .aggregate(&["session_id"], session_summaries)
        .join(
            SESSION_SALES,
            JoinKind::Left,
            &[("session_id", "session_id")],
            &["conversions"],
        )
        .calculated("engaged_s", "engaged_ms / 1000.0")
        .calculated(
            "bounced",
            "pages === 1 && (engaged_ms ?? 0) < 10000 ? 1 : 0",
        )
        .calculated("converted", "(conversions ?? 0) > 0 ? 1 : 0"),
        Wanted::over(
            DAILY,
            PAGEVIEWS_TABLE,
            "One row per application, day and visitor: counting them counts each day's visitors.",
        )
        .aggregate(&["site", "day", "identity"], vec![Summary::count("page_views")]),
        Wanted::over(
            FUNNEL,
            PAGEVIEWS_TABLE,
            "One row per session, and which steps it reached, in order. To choose other steps, \
             change the formulas of at_1, at_2 and at_3: each is the time a row counts as the step.",
        )
        .calculated("step", "\"page\"")
        .calculated("name", "\"\"")
        .select(&[
            "site", "session:session_id", "country", "device", "platform", "source", "medium", "campaign",
            "campaign_id", "adgroup_id", "ad_id", "path", "entry", "day", "created_at", "step",
            "name",
        ])
        .union(EVENTS)
        .union(SALES)
        .filter("session_id !== null")
        .calculated("at_1", "step === \"page\" ? created_at : null")
        .calculated(
            "at_2",
            "(step === \"page\" && entry === false) || step === \"event\" ? created_at : null",
        )
        .calculated("at_3", "step === \"conversion\" ? created_at : null")
        .aggregate(&["session_id"], funnel_steps)
        .calculated("step_1_landed", "at_1 !== null ? 1 : 0")
        .calculated("step_2_engaged", "step_1_landed === 1 && at_2 !== null && at_2 >= at_1 ? 1 : 0")
        .calculated(
            "step_3_converted",
            "step_2_engaged === 1 && at_3 !== null && at_3 >= at_2 ? 1 : 0",
        ),
        Wanted::over(
            DELIVERIES,
            "vc_deliveries",
            "Every conversion, funnel event and adjustment to send to an ad platform, and what \
             became of it.",
        )
        .calculated("destination_name", "destinationⱵname")
        .calculated("platform", "destinationⱵplatform")
        .calculated("conversion_name", "conversionⱵname")
        .calculated("site", "conversionⱵsite")
        .calculated("what", "conversionⱵkind ?? kind")
        .select(&[
            "destination_name", "platform", "conversion_name", "site", "what", "status",
            "last_error", "attempts", "with_click", "with_browser_id", "with_address",
            "with_email", "with_phone", "day", "created_at", "sent_at",
        ]),
        Wanted::over(
            CONSENTS,
            "vc_consents",
            "Every consent choice: what it allowed, under which regime, and how it was made.",
        )
        .calculated("analytics_accepted", "analytics === true ? 1 : 0")
        .calculated("advertising_accepted", "advertising === true ? 1 : 0")
        .select(&[
            "regime", "region", "method", "analytics_accepted", "advertising_accepted", "day",
            "created_at",
        ]),
    ]
}

/// The datasets of the experiments' dashboard, over the Astro module's table.
fn experiment_datasets() -> Vec<Wanted> {
    let of_a_visitor = ["site", "experiment", "variant", "visitor"];
    vec![
        Wanted::over(
            EXPERIMENT_SALES,
            EXPOSURES_TABLE,
            "The conversions of each visitor an A/B test was shown to, within 7 days after.",
        )
        .select(&[
            "site",
            "experiment",
            "variant",
            "visitor",
            "created_at:exposed_at",
        ])
        .join(
            SALES,
            JoinKind::Inner,
            &[("visitor", "visitor")],
            &[
                "name",
                "revenue",
                "currency",
                "counted",
                "platform",
                "source",
                "medium",
                "campaign",
                "campaign_id",
                "adgroup_id",
                "ad_id",
                "day",
                "created_at",
            ],
        )
        .filter("counted === 1 && created_at >= exposed_at")
        .filter("created_at.getTime() - exposed_at.getTime() <= 604800000"),
        Wanted {
            name: EXPERIMENT_SALES_BY_VISITOR,
            description: "How many conversions each visitor of an A/B test had.",
            base: From::Dataset(EXPERIMENT_SALES),
            ops: Vec::new(),
        }
        .aggregate(&of_a_visitor, vec![Summary::count("conversions")]),
        Wanted::over(
            EXPERIMENT_VISITORS,
            EXPOSURES_TABLE,
            "One row per visitor and A/B test, and whether they converted within 7 days.",
        )
        .select(&[
            "site",
            "experiment",
            "variant",
            "visitor",
            "path",
            "created_at",
        ])
        .join(
            EXPERIMENT_SALES_BY_VISITOR,
            JoinKind::Left,
            &of_a_visitor.map(|c| (c, c)),
            &["conversions"],
        )
        .calculated("converted", "(conversions ?? 0) > 0 ? 1 : 0"),
    ]
}

// --- the dashboards --------------------------------------------------------------

/// The tiles of a dashboard, from the top down.
#[derive(Default)]
struct Tiles {
    tiles: Vec<Json>,
    y: u64,
}

impl Tiles {
    /// A row of panels `h` high, each with its id and width.
    fn row(&mut self, h: u64, panels: Vec<(&str, u64, Panel)>) -> Result<()> {
        let mut x = 0;
        for (id, w, panel) in panels {
            self.tiles.push(json!({
                "id": id,
                "panel": serde_json::to_value(panel)
                    .map_err(|e| Error::invalid(format!("a panel did not serialise: {e}")))?,
                "x": x, "y": self.y, "w": w, "h": h,
            }));
            x += w;
        }
        self.y += h;
        Ok(())
    }
}

fn titled(title: &str, body: PanelBody) -> Panel {
    Panel {
        title: Some(title.to_owned()),
        ..Panel::new(body)
    }
}

fn text(title: &str, markdown: &str) -> Panel {
    titled(
        title,
        PanelBody::Text {
            markdown: markdown.to_owned(),
        },
    )
}

fn card(
    title: &str,
    dataset: DatasetId,
    function: CardFunction,
    column: Option<&str>,
    style: NumberStyle,
) -> StatCardPanel {
    StatCardPanel {
        title: title.to_owned(),
        card: StatCard {
            dataset,
            value: CardValue {
                function,
                column: column.map(str::to_owned),
            },
            filter: None,
            time: None,
            comparison: Comparison::None,
            sparkline: false,
            periods: None,
            format: CardFormat {
                style,
                ..CardFormat::default()
            },
            higher_is_better: true,
        },
    }
}

struct StatCardPanel {
    title: String,
    card: StatCard,
}

impl StatCardPanel {
    fn filter(mut self, formula: &str) -> Self {
        self.card.filter = Some(formula.to_owned());
        self
    }

    fn lower_is_better(mut self) -> Self {
        self.card.higher_is_better = false;
        self
    }

    fn suffix(mut self, suffix: &str) -> Self {
        self.card.format.suffix = Some(suffix.to_owned());
        self.card.format.decimals = Some(0);
        self
    }

    fn panel(self) -> Panel {
        titled(&self.title, PanelBody::StatCard(self.card))
    }
}

fn fields(names: &[&str]) -> Vec<FieldDef> {
    names.iter().map(|n| FieldDef::of(*n)).collect()
}

fn table(
    title: &str,
    data: DataRef,
    rows: &[&str],
    columns: &[&str],
    cells: Vec<Cell>,
    totals: bool,
) -> Panel {
    titled(
        title,
        PanelBody::SummaryTable {
            spec: TableSpec {
                data,
                fold: None,
                rows: fields(rows),
                columns: fields(columns),
                cells,
                totals,
            },
        },
    )
}

/// How many rows there are a day, a line for each application.
fn daily_line(title: &str, data: DataRef) -> Panel {
    let layer = Layer::new(Mark::Line, Stat::Count)
        .with(Channel::X, FieldDef::of("day"))
        .with(Channel::Color, FieldDef::of("site"));
    titled(
        title,
        PanelBody::Plot {
            spec: PlotSpec::single(data, layer),
        },
    )
}

fn mean(column: &str) -> Cell {
    Cell::of(AggregateFn::Mean, column)
}

fn sum(column: &str) -> Cell {
    Cell::of(AggregateFn::Sum, column)
}

/// The columns of a dashboard's datasets that hold the same thing.
fn links(datasets: &Datasets, groups: &[(&str, &[&str])]) -> Result<Json> {
    let mut out = Vec::new();
    for (column, names) in groups {
        let mut group = Vec::new();
        for name in *names {
            // `dataset#column` where it is called something else there.
            let (dataset, column) = name.split_once('#').unwrap_or((name, column));
            group.push(json!({ "dataset": datasets.id(dataset)?, "column": column }));
        }
        out.push(Json::Array(group));
    }
    Ok(Json::Array(out))
}

#[allow(clippy::too_many_lines)]
fn traffic_state(datasets: &Datasets, stream: Option<Uuid>) -> Result<Json> {
    use CardFunction::{Count, CountDistinct, Mean};
    use NumberStyle::{Number, Percent};
    let (pageviews, sessions) = (datasets.id(PAGEVIEWS)?, datasets.id(SESSIONS)?);
    let (views, visits) = (datasets.data(PAGEVIEWS)?, datasets.data(SESSIONS)?);
    let quality = || vec![Cell::count(), mean("bounced"), mean("engaged_s")];
    let mut tiles = Tiles::default();
    tiles.row(
        3,
        vec![("about", 12, text("How to read this", TRAFFIC_TEXT))],
    )?;
    tiles.row(
        3,
        vec![
            (
                "live",
                2,
                card(
                    "Visitors now (last 5 minutes)",
                    pageviews,
                    CountDistinct,
                    Some("identity"),
                    Number,
                )
                .filter("created_at >= new Date(Date.now() - 300000)")
                .panel(),
            ),
            (
                "visitors",
                2,
                card(
                    "Visitors",
                    pageviews,
                    CountDistinct,
                    Some("identity"),
                    Number,
                )
                .panel(),
            ),
            (
                "views",
                2,
                card("Page views", pageviews, Count, None, Number).panel(),
            ),
            (
                "sessions",
                2,
                card("Sessions", sessions, Count, None, Number).panel(),
            ),
            (
                "bounce",
                2,
                card("Bounce rate", sessions, Mean, Some("bounced"), Percent)
                    .lower_is_better()
                    .panel(),
            ),
            (
                "engaged",
                2,
                card(
                    "Engaged time per session",
                    sessions,
                    Mean,
                    Some("engaged_s"),
                    Number,
                )
                .suffix(" s")
                .panel(),
            ),
        ],
    )?;
    tiles.row(
        5,
        vec![
            (
                "visitors_by_day",
                4,
                daily_line("Visitors by day", datasets.data(DAILY)?),
            ),
            (
                "views_by_day",
                4,
                daily_line("Page views by day", views.clone()),
            ),
            (
                "sessions_by_day",
                4,
                daily_line("Sessions by day", visits.clone()),
            ),
        ],
    )?;
    tiles.row(
        6,
        vec![
            (
                "sites",
                4,
                table(
                    "Applications",
                    visits.clone(),
                    &["site"],
                    &[],
                    quality(),
                    false,
                ),
            ),
            (
                "campaigns",
                8,
                table(
                    "Campaigns",
                    visits.clone(),
                    &["platform", "source", "medium", "campaign"],
                    &[],
                    quality(),
                    false,
                ),
            ),
        ],
    )?;
    tiles.row(
        6,
        vec![
            (
                "pages",
                6,
                table(
                    "Pages",
                    views,
                    &["site", "path"],
                    &[],
                    vec![Cell::count(), mean("engaged_s")],
                    false,
                ),
            ),
            (
                "entries",
                6,
                table(
                    "Entry pages",
                    visits.clone(),
                    &["site", "entry_page"],
                    &[],
                    quality(),
                    false,
                ),
            ),
        ],
    )?;
    tiles.row(
        6,
        vec![
            (
                "referrers",
                3,
                table(
                    "Referrers",
                    visits.clone(),
                    &["referrer_host"],
                    &[],
                    vec![Cell::count()],
                    false,
                ),
            ),
            (
                "countries",
                3,
                table(
                    "Countries",
                    visits.clone(),
                    &["country"],
                    &[],
                    vec![Cell::count()],
                    false,
                ),
            ),
            (
                "devices",
                3,
                table(
                    "Devices",
                    visits,
                    &["device", "browser"],
                    &[],
                    vec![Cell::count()],
                    false,
                ),
            ),
            (
                "events",
                3,
                table(
                    "Events",
                    datasets.data(EVENTS)?,
                    &["site", "name"],
                    &[],
                    vec![Cell::count()],
                    false,
                ),
            ),
        ],
    )?;
    let mut state = json!({
        "tiles": tiles.tiles,
        "refresh": 60,
        "links": links(datasets, &[
            ("site", &[PAGEVIEWS, SESSIONS, DAILY, EVENTS]),
            ("day", &[PAGEVIEWS, SESSIONS, DAILY, EVENTS]),
            ("country", &[PAGEVIEWS, SESSIONS]),
            ("region", &[PAGEVIEWS, SESSIONS]),
            ("device", &[PAGEVIEWS, SESSIONS]),
            ("browser", &[PAGEVIEWS, SESSIONS]),
        ])?,
    });
    if let Some(stream) = stream {
        state["live"] = json!({ "stream": stream, "tiles": ["live"] });
    }
    Ok(state)
}

#[allow(clippy::too_many_lines)]
fn conversions_state(datasets: &Datasets) -> Result<Json> {
    use CardFunction::{Mean, Sum};
    use NumberStyle::{Number, Percent};
    let (sales_id, sessions_id) = (datasets.id(SALES)?, datasets.id(SESSIONS)?);
    let sales = || datasets.data(SALES);
    let money = || vec![sum("counted"), sum("revenue")];
    let credited = |title: &str, rows: &[&str]| -> Result<Panel> {
        Ok(table(title, sales()?, rows, &["currency"], money(), false))
    };
    let rates = |title: &str, rows: &[&str]| -> Result<Panel> {
        let cells = vec![Cell::count(), mean("converted")];
        Ok(table(
            title,
            datasets.data(SESSIONS)?,
            rows,
            &[],
            cells,
            false,
        ))
    };
    let funnel = PlotSpec {
        fold: Some(Fold {
            columns: ["step_1_landed", "step_2_engaged", "step_3_converted"]
                .map(str::to_owned)
                .to_vec(),
            key: "step".to_owned(),
            value: "reached".to_owned(),
            pairs: None,
        }),
        ..PlotSpec::single(
            datasets.data(FUNNEL)?,
            Layer::new(
                Mark::Bar,
                Stat::Aggregate {
                    function: AggregateFn::Sum,
                    channel: None,
                },
            )
            .with(Channel::X, FieldDef::of("step"))
            .with(Channel::Y, FieldDef::of("reached")),
        )
    };
    let mut tiles = Tiles::default();
    tiles.row(
        4,
        vec![("about", 12, text("How to read this", CONVERSIONS_TEXT))],
    )?;
    tiles.row(
        3,
        vec![
            (
                "count",
                4,
                card("Conversions", sales_id, Sum, Some("counted"), Number).panel(),
            ),
            (
                "rate",
                4,
                card(
                    "Conversion rate (share of sessions)",
                    sessions_id,
                    Mean,
                    Some("converted"),
                    Percent,
                )
                .panel(),
            ),
            (
                "no_consent",
                4,
                card(
                    "Not tied to an ad: advertising not allowed",
                    sales_id,
                    Mean,
                    Some("no_consent"),
                    Percent,
                )
                .lower_is_better()
                .panel(),
            ),
        ],
    )?;
    tiles.row(
        5,
        vec![
            ("by_day", 6, daily_line("Conversions by day", sales()?)),
            (
                "by_name",
                6,
                credited("Conversions and revenue", &["site", "name"])?,
            ),
        ],
    )?;
    tiles.row(
        6,
        vec![
            (
                "last_platform",
                6,
                credited("By last click: platform", &["platform", "source", "medium"])?,
            ),
            (
                "first_platform",
                6,
                credited(
                    "By first source: platform",
                    &["first_platform", "first_source", "first_medium"],
                )?,
            ),
        ],
    )?;
    tiles.row(
        6,
        vec![
            (
                "last_campaign",
                6,
                credited(
                    "By last click: campaign",
                    &["platform", "campaign", "campaign_id"],
                )?,
            ),
            (
                "first_campaign",
                6,
                credited(
                    "By first source: campaign",
                    &["first_platform", "first_campaign", "first_campaign_id"],
                )?,
            ),
        ],
    )?;
    tiles.row(
        6,
        vec![
            (
                "last_ad",
                6,
                credited(
                    "By last click: ad group or ad set, and ad",
                    &["platform", "campaign_id", "adgroup_id", "ad_id"],
                )?,
            ),
            (
                "first_ad",
                6,
                credited(
                    "By first source: ad group or ad set, and ad",
                    &[
                        "first_platform",
                        "first_campaign_id",
                        "first_adgroup_id",
                        "first_ad_id",
                    ],
                )?,
            ),
        ],
    )?;
    tiles.row(
        6,
        vec![
            (
                "rate_by_campaign",
                6,
                rates(
                    "Conversion rate by the session's campaign",
                    &["platform", "campaign", "campaign_id"],
                )?,
            ),
            (
                "rate_by_ad",
                6,
                rates(
                    "Conversion rate by the session's ad",
                    &["platform", "adgroup_id", "ad_id"],
                )?,
            ),
        ],
    )?;
    tiles.row(
        6,
        vec![
            (
                "journeys",
                6,
                table(
                    "Journeys: landed on (rows), converted on (columns)",
                    sales()?,
                    &["landing_site"],
                    &["site"],
                    vec![sum("counted")],
                    false,
                ),
            ),
            (
                "funnel",
                6,
                titled(
                    "Funnel: sessions that reached each step",
                    PanelBody::Plot { spec: funnel },
                ),
            ),
        ],
    )?;
    tiles.row(
        3,
        vec![("consent", 12, text("Delivery and consent", CONSENT_TEXT))],
    )?;
    tiles.row(
        6,
        vec![
            (
                "deliveries",
                6,
                table(
                    "Deliveries by destination and status",
                    datasets.data(DELIVERIES)?,
                    &["destination_name", "what"],
                    &["status"],
                    vec![Cell::count()],
                    true,
                ),
            ),
            (
                "coverage",
                6,
                table(
                    "What was sent could be matched with (share of deliveries)",
                    datasets.data(DELIVERIES)?,
                    &["destination_name"],
                    &[],
                    [
                        "with_click",
                        "with_browser_id",
                        "with_address",
                        "with_email",
                        "with_phone",
                    ]
                    .map(mean)
                    .to_vec(),
                    false,
                ),
            ),
        ],
    )?;
    tiles.row(
        6,
        vec![
            (
                "attribution",
                6,
                table(
                    "Tied to an ad?",
                    sales()?,
                    &["regime"],
                    &["attribution"],
                    vec![Cell::count()],
                    true,
                ),
            ),
            (
                "choices",
                6,
                table(
                    "Consent choices: share that accepted",
                    datasets.data(CONSENTS)?,
                    &["regime", "method"],
                    &[],
                    vec![
                        Cell::count(),
                        mean("analytics_accepted"),
                        mean("advertising_accepted"),
                    ],
                    false,
                ),
            ),
        ],
    )?;
    let mut groups: Vec<(&str, &[&str])> = vec![
        ("site", &[SALES, SESSIONS, FUNNEL, DELIVERIES]),
        ("day", &[SALES, SESSIONS, FUNNEL, DELIVERIES, CONSENTS]),
        ("regime", &[SALES, SESSIONS, CONSENTS]),
        ("name", &[SALES, "Visits: deliveries#conversion_name"]),
    ];
    for column in ORIGIN {
        groups.push((column, &[SALES, SESSIONS, FUNNEL]));
    }
    Ok(json!({
        "tiles": tiles.tiles,
        "refresh": 300,
        "links": links(datasets, &groups)?,
    }))
}

fn experiments_state(datasets: &Datasets) -> Result<Json> {
    let bought = |title: &str, rows: &[&str]| -> Result<Panel> {
        Ok(table(
            title,
            datasets.data(EXPERIMENT_SALES)?,
            rows,
            &["currency"],
            vec![Cell::count(), sum("revenue")],
            false,
        ))
    };
    let mut tiles = Tiles::default();
    tiles.row(
        3,
        vec![("about", 12, text("How to read this", EXPERIMENTS_TEXT))],
    )?;
    tiles.row(
        6,
        vec![
            (
                "variants",
                6,
                table(
                    "Visitors and conversion rate by variant",
                    datasets.data(EXPERIMENT_VISITORS)?,
                    &["experiment", "variant"],
                    &[],
                    vec![Cell::count(), mean("converted")],
                    false,
                ),
            ),
            (
                "revenue",
                6,
                bought(
                    "Conversions and revenue by variant",
                    &["experiment", "variant"],
                )?,
            ),
        ],
    )?;
    tiles.row(
        7,
        vec![
            (
                "campaigns",
                6,
                bought(
                    "By platform and campaign",
                    &["experiment", "variant", "platform", "campaign"],
                )?,
            ),
            (
                "ads",
                6,
                bought(
                    "By ad",
                    &["experiment", "variant", "platform", "campaign_id", "ad_id"],
                )?,
            ),
        ],
    )?;
    let both: &[&str] = &[EXPERIMENT_VISITORS, EXPERIMENT_SALES];
    Ok(json!({
        "tiles": tiles.tiles,
        "refresh": 300,
        "links": links(
            datasets,
            &[("site", both), ("experiment", both), ("variant", both)],
        )?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dashboards_are_ones_the_analytics_ui_accepts() {
        let mut datasets = Datasets::default();
        for wanted in visits_datasets().into_iter().chain(experiment_datasets()) {
            datasets.0.insert(wanted.name, DatasetId::new());
        }
        for state in [
            traffic_state(&datasets, Some(Uuid::new_v4())).unwrap(),
            conversions_state(&datasets).unwrap(),
            experiments_state(&datasets).unwrap(),
        ] {
            check_state(WorkspaceKind::Dashboard, &state).unwrap();
            // What is live and what is linked is checked too.
            let mut broken = state.clone();
            broken["live"] = json!({ "stream": "not an id", "tiles": [] });
            assert!(check_state(WorkspaceKind::Dashboard, &broken).is_err());
            let mut broken = state.clone();
            let twice = broken["links"][0][0].clone();
            broken["links"] = json!([[twice.clone(), twice]]);
            assert!(check_state(WorkspaceKind::Dashboard, &broken).is_err());
        }
    }
}
