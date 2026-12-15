// What a list screen shows while it has nothing in it: what the thing is, in a
// sentence or two, and the first steps to make one, rather than a bare "No
// tables yet." under the column headings.
//
// Shown only once the list has loaded and holds nothing; a load that failed has
// its own error, and a list that a filter emptied says so on its own screen.
// Tabler's `.empty` block does the layout. Inside a table it takes the whole row
// (`EmptyRow`), so the screen keeps its card and its headings.

import type { ReactNode } from "react";
import Button from "react-bootstrap/Button";

/** One first step: a button, the first of them the primary one. */
export type EmptyAction = { label: ReactNode; onClick: () => void; icon?: ReactNode };

export function EmptyState({
  icon,
  title,
  children,
  actions = [],
}: {
  icon?: ReactNode;
  title: ReactNode;
  /** What the thing is and why one would make one. */
  children?: ReactNode;
  actions?: EmptyAction[];
}) {
  return (
    <div className="empty">
      {icon && <div className="empty-icon">{icon}</div>}
      <p className="empty-title">{title}</p>
      {children && <p className="empty-subtitle text-secondary">{children}</p>}
      {actions.length > 0 && (
        <div className="empty-action d-flex flex-wrap justify-content-center gap-2">
          {actions.map((action, i) => (
            <Button key={i} variant={i === 0 ? "primary" : "outline-secondary"} onClick={action.onClick}>
              {action.icon}
              {action.label}
            </Button>
          ))}
        </div>
      )}
    </div>
  );
}

/** {@link EmptyState} as the one row of an empty table, `columns` wide. */
export function EmptyRow({ columns, ...state }: { columns: number } & Parameters<typeof EmptyState>[0]) {
  return (
    <tr>
      <td colSpan={columns} className="p-0">
        <EmptyState {...state} />
      </td>
    </tr>
  );
}
