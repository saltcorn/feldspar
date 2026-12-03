// The tabs under the Tables page's header, shared by the tables list and the
// database connections list. The two are separate routes, so each tab is a link
// rather than a panel, and whichever screen is showing marks its own tab. The
// markup is Tabler's `.nav-underline`, as on the Settings page.

import { useT } from "../i18n";

export type TablesTab = "tables" | "connections";

export function TablesTabs({ active }: { active: TablesTab }) {
  const { t } = useT();
  const tabs: { id: TablesTab; href: string; label: string }[] = [
    { id: "tables", href: "#/tables", label: t("All") },
    { id: "connections", href: "#/db-connections", label: t("Connections") },
  ];
  return (
    <ul className="nav nav-underline mb-3">
      {tabs.map((tab) => (
        <li className="nav-item" key={tab.id}>
          <a
            href={tab.href}
            className={`nav-link${tab.id === active ? " active" : ""}`}
            aria-current={tab.id === active ? "page" : undefined}
          >
            {tab.label}
          </a>
        </li>
      ))}
    </ul>
  );
}
