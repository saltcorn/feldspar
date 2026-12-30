// Which version of an application the form was loaded from.
//
// The form saves the whole record as it is edited, so a form opened before
// somebody else's change (an agent's, another tab's) would undo that change
// with its first save. It sends the revision it holds; the server refuses one
// that is no longer the stored one with a 409, and the form offers a reload.

/** The revision a form holds, kept up with the form's own saves. */
export class AppRevision {
  private current: string | undefined;

  /** The form was loaded with, or has saved, `revision`. */
  loaded(revision: string): void {
    this.current = revision;
  }

  /** `body`, saying which revision it was made from. */
  sent<B extends object>(body: B): B & { revision?: string } {
    return this.current === undefined ? body : { ...body, revision: this.current };
  }

  /** Something on this screen saved the application itself, taking it from
   * `before` to `after`. Followed only when `before` is what the form holds:
   * otherwise there is a change the form has not seen. */
  moved(before: string, after: string): void {
    if (this.current === before) this.current = after;
  }
}

/** Whether a save was refused because the application changed meanwhile. */
export function changedElsewhere(err: unknown): boolean {
  return err instanceof Error && (err as { status?: number }).status === 409;
}
