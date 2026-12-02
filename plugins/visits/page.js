// **The destinations page** (TODO-web-analytics WA4.5): `GET /_feldspar/routes/visits/destinations`
// on the admin host, linked from the module's card. For admins: each destination, what is wrong
// with it, its last test conversion and its health (`health.js`), as the delivery service last
// wrote them. It only reads; a destination is edited in the `vc_destinations` table.

"use strict";

const ADMIN_ROLE = 1;

const escape = (value) =>
  String(value === null || value === undefined ? "" : value).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

/** A JSON field's value, parsed when it is text. */
function object(value) {
  if (typeof value !== "string") return value || null;
  try {
    return JSON.parse(value);
  } catch (_) {
    return null;
  }
}

function destinationHtml(row) {
  const health = object(row.health);
  const parts = [`<h2>${escape(row.name)} <small>(${escape(row.platform)}${row.enabled ? "" : ", disabled"})</small></h2>`];
  if (row.problem) parts.push(`<p><strong>Needs fixing:</strong> ${escape(row.problem)}</p>`);
  if (row.test_result) parts.push(`<p>Last test conversion: ${escape(row.test_result)}</p>`);
  if (!health) {
    parts.push("<p>Nothing has been reported yet.</p>");
    return parts.join("\n");
  }
  parts.push(
    `<p>In the last ${escape(health.days)} days: ${escape(health.sent)} sent, ${escape(health.pending)} waiting, ` +
      `${escape(health.failed)} failed, ${escape(health.skipped)} skipped.</p>`,
  );
  if (health.inputs && health.inputs.length) {
    const rows = health.inputs.map((i) => `<tr><td>${escape(i.label)}</td><td>${escape(i.share)}%</td><td>${escape(i.advice)}</td></tr>`);
    parts.push(
      `<p>What the last ${escape(health.sampled)} events sent could be matched with. The more of each, the more ` +
        "conversions the platform can tie to an ad.</p>" +
        `<table><thead><tr><th>Matched by</th><th>Events</th><th>To improve it</th></tr></thead><tbody>${rows.join("")}</tbody></table>`,
    );
  }
  if (health.failures && health.failures.length) {
    parts.push(`<p>Why deliveries failed:</p><ul>${health.failures.map((f) => `<li>${escape(f.count)} × ${escape(f.reason)}</li>`).join("")}</ul>`);
  }
  if (row.platform === "meta") parts.push("<p>Meta has no way to withdraw a conversion, so refunds are not reported to it.</p>");
  return parts.join("\n");
}

/** The page for `destinations` rows. */
function pageHtml(destinations) {
  const body = destinations.length
    ? destinations.map(destinationHtml).join("\n")
    : "<p>There are no destinations. Add one as a row of the table vc_destinations.</p>";
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Conversion destinations</title></head><body><h1>Conversion destinations</h1>\n${body}\n</body></html>`;
}

/** The route. `read` answers the rows; a test gives its own. */
async function destinationsPage(req, res, read) {
  if (!req.user || Number(req.user.role_id) !== ADMIN_ROLE) {
    res.status(403).type("text").send("Only an admin may see this page.");
    return;
  }
  const rows = read ? await read() : await require("@saltcorn/data/models/table").findOne("vc_destinations").getRows({}, { orderBy: "name" });
  res.set("cache-control", "no-store");
  res.send(pageHtml(rows));
}

const routes = [{ method: "get", url: "/destinations", callback: (req, res) => destinationsPage(req, res) }];

module.exports = { routes, destinationsPage, pageHtml };
