// Rendering a `FormField[]` settings spec as a plain form.
//
// This is the shared half of the design's "settings as data" move (§6.2, §13.3).
// A framework declares its settings, a file-store backend declares its settings,
// and — post-MVP — actions, agents and model providers will too. All of them
// answer the same question in the same vocabulary, so the admin UI renders them
// with the same code and knows nothing about any particular one.
//
// It lives here rather than inside a screen because there are now two consumers
// (`ApplicationForm` and `FileStoreForm`), and a copy in each would be two places
// for the rendering of one vocabulary to drift. `ui/form-runtime` (§12) is the
// eventual home; until it exists this is the plain-form stand-in, and having a
// single stand-in is what makes replacing it a one-file change.

import type { ReactNode } from "react";
import Form from "react-bootstrap/Form";

import { CodeEditor } from "./CodeEditor";
import { HelpLink } from "./HelpLink";
import type { CodeScope } from "./codeTypes";
import { T } from "./i18n";
import type { ExtraOption } from "./newFileStore";
import { withSections } from "./settingSections";
import { patternProblem } from "./settingPattern";

/** One settings field, structurally matching the API's `form_field_schema`.
 *
 * Declared here rather than imported from a specific endpoint's response type,
 * so this module does not depend on whose settings it is rendering — which is
 * the whole point of the shared vocabulary. */
export type FieldSpec = {
  name: string;
  label: string;
  type: string;
  required: boolean;
  default?: unknown | null;
  options: unknown[];
  /** The label each of {@link options} is shown with, in the same order
   * (`"warning: also what is about to fail"` for `"warning"`). Absent or empty
   * shows each value as itself; what is stored is still the value. */
  option_labels?: string[] | null;
  /** Render as a text area: the value is many lines, not one. A hint the field
   * declares, so no screen has to know that some particular setting happens to
   * hold an SSH key or a certificate. */
  multiline: boolean;
  /** The value is a secret (§11.1): render a password input, and expect the
   * value handed here to be the redaction sentinel rather than the stored key.
   * Submitting the sentinel unchanged keeps what the server has, which is what
   * makes editing a provider's other settings safe. */
  secret?: boolean;
  /** The value is set when the thing is created and fixed afterwards — a git
   * store's working-copy directory names where the checkout was put, so an edit
   * would abandon it rather than move it.
   *
   * Rendered read-only on an edit (`locked` below). The server does not trust
   * that: it puts the stored value back over whatever a save submits. This is
   * the courtesy of not offering a control that does nothing, not the rule. */
  create_only?: boolean;
  /** The value is source code in this language (`"javascript"`), so it is edited
   * in a code editor rather than a text area (§12.2). A hint on the declaration
   * for the same reason `multiline` is one: no screen should know that a
   * particular action's particular setting happens to hold a program. */
  code_language?: string | null;
  /** When the setting applies: every named setting holds one of its values
   * (v1's `showIf`). Empty or absent means always. A setting that does not
   * apply is not shown, and the server does not require it. */
  show_if?: ShowIfCondition[];
  /** The heading of a group of settings that starts with this one (v1's
   * `section_header`), drawn above it; absent for a setting that continues the
   * group before it. Presentation only, so it is declared on the field rather
   * than as an entry of the spec that is not a setting. */
  section?: string | null;
  /** The id of the application settings tab the setting is shown on
   * (`settingsTabs.ts`); absent for the tab holding the framework choice. */
  tab?: string | null;
  /** A sentence or two under the control (v1's `sublabel`): what to enter and
   * where to find it. */
  sublabel?: string | null;
  /** The help topic that explains the setting at length (v1's `help`): a
   * question-mark beside the sublabel, or the label when there is none, opens it
   * in a popup (`HelpLink.tsx`). */
  help_topic?: string | null;
  /** A regular expression a non-empty text value must match in full (v1's
   * `regexp`), checked as the admin types and again on save. */
  pattern?: string | null;
  /** What to say when {@link pattern} does not match (v1's `re_invalid_error`). */
  pattern_error?: string | null;
  /** The environment variable a blank value leaves the job to, with its value
   * on the server now (null when unset): shown under the empty control, so a
   * cleared setting that still takes effect from the environment says so. */
  env_fallback?: { name: string; value?: string | null } | null;
};

/** One condition of a `show_if`: setting `name` must hold one of `values`. */
export type ShowIfCondition = { name: string; values: unknown[] };

/** Something the form shows only while its conditions hold (v1's `showIf`):
 * a setting ({@link FieldSpec}), or a target's operation button. */
export type Conditional = { show_if?: ShowIfCondition[] };

/** Whether `item` is shown: every condition in its `show_if` holds for the
 * form's current `values`. A setting the form has no value for yet counts as
 * its default, looked up in `spec`. Compared as text, which is how a form holds
 * every value — a checkbox is `"true"`. */
export function isShown(
  item: Conditional,
  spec: readonly FieldSpec[],
  values: Record<string, string>,
): boolean {
  return (item.show_if ?? []).every(({ name, values: allowed }) => {
    const setting = spec.find((f) => f.name === name);
    const current = values[name] ?? (setting ? asString(setting.default) : "");
    return allowed.some((v) => asString(v) === current);
  });
}

/** What the server substitutes for a secret setting's value on read, and what it
 * reads back as "unchanged" on write (`sc_types::SECRET_SENTINEL`).
 *
 * Duplicated here rather than imported because it is a *protocol* constant — it
 * travels in the JSON — and the client's copy having to match is the same
 * arrangement every other field name in this file lives under. */
export const SECRET_SENTINEL = "••••••••";

/** What the select shows for `field`'s option at `index`: its declared label,
 * or the value itself when there is none. */
export function optionLabel(field: Pick<FieldSpec, "options" | "option_labels">, index: number): string {
  return field.option_labels?.[index] || asString(field.options[index]);
}

/** Read a config value as a display string (config bags arrive as `unknown`). */
export function asString(value: unknown): string {
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return "";
}

/** Read one stored config value as the text the form edits it as.
 *
 * A `json` setting — a rich type's `options`, a File kind's `mime_allow`, an
 * `insert_row` action's field→formula map — is stored as an object or an array
 * and edited as JSON text, so it is stringified rather than dropped. (`asString`
 * yields "" for those, which is right for a one-line summary and wrong for a
 * form that has to hand the value back unchanged.) */
export function configText(value: unknown): string {
  if (value !== null && typeof value === "object") return JSON.stringify(value, null, 2);
  return asString(value);
}

/** Read a stored config bag (an `unknown`) into the string map the form edits. */
export function readConfig(raw: unknown): Record<string, string> {
  const out: Record<string, string> = {};
  if (raw && typeof raw === "object") {
    for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
      out[key] = configText(value);
    }
  }
  return out;
}

/** Coerce the string form values back to the types the spec declares, dropping
 * empty optional settings.
 *
 * A *required* setting left empty is deliberately passed through rather than
 * defaulted or blocked here: the server validates against the same spec and its
 * message names the offending setting, which is a better error than anything the
 * form could invent, and it keeps one authority for what "valid" means. */
export function buildConfig(
  spec: FieldSpec[],
  values: Record<string, string>,
): Record<string, unknown> {
  const config: Record<string, unknown> = {};
  for (const field of spec) {
    const raw = values[field.name] ?? asString(field.default);
    if (field.type === "bool") {
      config[field.name] = raw === "true";
      continue;
    }
    if (raw.trim() === "") continue;
    if (field.type === "json") {
      // A `json` setting (a rich type's `options`, a File kind's `mime_allow`)
      // is entered as JSON text and parsed here, so it reaches the server as the
      // array/object it declares rather than a string. Invalid JSON is passed
      // through unchanged, letting the server's validation name the mistake
      // rather than this form inventing one.
      try {
        config[field.name] = JSON.parse(raw);
      } catch {
        config[field.name] = raw;
      }
      continue;
    }
    config[field.name] = field.type === "int" || field.type === "float" ? Number(raw) : raw;
  }
  return config;
}

/** The initial form values for a spec: whatever is stored, else each field's
 * declared default. */
export function initialValues(
  spec: FieldSpec[],
  stored: Record<string, string>,
): Record<string, string> {
  const values: Record<string, string> = {};
  for (const field of spec) {
    values[field.name] = stored[field.name] ?? asString(field.default);
  }
  return values;
}

/** One setting rendered as a plain control: a select when it restricts options,
 * a checkbox/number/text otherwise.
 *
 * `locked` means "the thing being configured already exists", which is what
 * turns a `create_only` field read-only. It is passed in rather than read from
 * the field because the field cannot know: the same spec renders the create form
 * and the edit form. */
export function SettingField({
  field,
  value,
  onChange,
  idPrefix = "cfg",
  locked = false,
  codeScope,
  extraOptions = [],
  pickerHint,
  pinned,
  onCommit,
  labelText,
}: {
  field: FieldSpec;
  value: string;
  onChange: (value: string) => void;
  /** The admin has finished with a typed value: the control lost focus, or
   * Enter was pressed in a one-line box (Enter then submits nothing). What a
   * form that saves as it is edited saves a text setting on, so a half-typed
   * value is not sent. Given the value, because a secret's control puts the
   * sentinel back on blur in the same event. Not called by a checkbox or a
   * select, whose every change is already finished. */
  onCommit?: (value: string) => void;
  idPrefix?: string;
  locked?: boolean;
  /** Why this setting cannot be edited here at all — a TLS key this host's
   * `feldspar.toml` pins. Read-only whatever `locked` says, with this sentence
   * under it in place of the create-only one. */
  pinned?: string;
  /** Makes the field a drop-down even while it has no choices, with this
   * sentence under it saying why there are none and what to do — an app icon
   * picked from a store that holds no images yet. A text box there would
   * invite typing a path the screen could have offered. */
  pickerHint?: string;
  /** Choices the *screen* adds after the field's own, each with its own label —
   * "Create a new local file store" at the end of a new application's store
   * picker. Passed in because the field only knows the values it may hold; what
   * else the screen can do with the answer is the screen's to offer. */
  extraOptions?: ExtraOption[];
  /** What a *code* setting's editor should declare in scope — the event a
   * trigger's body will run in. Passed in because the screen knows the event and
   * the field knows it is code, and neither knows both. */
  codeScope?: CodeScope;
  /** The label as shown, in place of `field.label`: a search result's, with
   * what the search found marked. */
  labelText?: ReactNode;
}) {
  const label = labelText ?? field.label;
  const controlId = `${idPrefix}-${field.name}`;
  const fixed = pinned !== undefined || (locked && Boolean(field.create_only));
  // Why the control cannot be edited, said once, wherever it is rendered.
  const fixedHint =
    pinned !== undefined ? (
      <Form.Text muted>{pinned}</Form.Text>
    ) : fixed ? (
      <Form.Text muted><T text="Chosen when this was created; it cannot be changed." /></Form.Text>
    ) : null;
  // The field's own description, under the control in every kind below.
  const fallback = field.env_fallback;
  const fromEnvironment =
    fallback?.value && asString(value).trim() === "" ? (
      <Form.Text className="d-block text-info">
        <T
          text="Blank, so {name} comes from the server's environment: {value}"
          values={{ name: <code>{fallback.name}</code>, value: <code>{fallback.value}</code> }}
        />
      </Form.Text>
    ) : null;
  // The help topic's question-mark: beside the sublabel, or beside the label
  // when there is no sublabel to put it next to (v1's placement). A code
  // setting's scope is the context it is filled in with.
  const help = field.help_topic ? (
    <HelpLink topic={field.help_topic} table={codeScope?.table} event={codeScope?.event} />
  ) : null;
  const labelHelp = field.sublabel ? null : help && <> {help}</>;
  const description =
    field.sublabel || fromEnvironment ? (
      <>
        {field.sublabel && (
          <Form.Text muted className="d-block">
            {field.sublabel}
            {help && <> {help}</>}
          </Form.Text>
        )}
        {fromEnvironment}
      </>
    ) : null;
  const choices = field.options.length + extraOptions.length;
  if (choices > 0 || pickerHint !== undefined) {
    return (
      <Form.Group className="mb-3" controlId={controlId}>
        <Form.Label>
          {label}
          {field.required && <span className="text-danger"> *</span>}
          {labelHelp}
        </Form.Label>
        <Form.Select
          value={value}
          disabled={fixed}
          onChange={(e) => onChange(e.target.value)}
        >
          <option value="">—</option>
          {field.options.map((opt, i) => {
            const s = asString(opt);
            return (
              <option key={s} value={s}>
                {optionLabel(field, i)}
              </option>
            );
          })}
          {extraOptions.map((opt) => (
            <option key={opt.value} value={opt.value}>
              {opt.label}
            </option>
          ))}
        </Form.Select>
        {description}
        {choices === 0 && pickerHint && <Form.Text muted>{pickerHint}</Form.Text>}
        {fixedHint}
      </Form.Group>
    );
  }
  if (field.type === "bool") {
    return (
      <Form.Group className="mb-3" controlId={controlId}>
        <Form.Check
          type="checkbox"
          label={<>{label}{labelHelp}</>}
          checked={value === "true"}
          disabled={fixed}
          onChange={(e) => onChange(e.target.checked ? "true" : "false")}
        />
        {description}
        {fixedHint}
      </Form.Group>
    );
  }
  if (field.code_language) {
    // Source code: an editor, with the sandbox's types loaded (see
    // `CodeEditor.tsx`). A required code setting carries no `required`
    // attribute — there is no form control to hang one on — and it does not need
    // one: the action refuses a blank body on save, with a message naming it.
    return (
      <Form.Group className="mb-3">
        <Form.Label htmlFor={controlId}>
          {label}
          {field.required && <span className="text-danger"> *</span>}
          {labelHelp}
        </Form.Label>
        <CodeEditor
          id={controlId}
          value={value}
          language={field.code_language}
          scope={codeScope}
          readOnly={fixed}
          onChange={onChange}
        />
        {description}
        {fixedHint}
      </Form.Group>
    );
  }
  if (field.type === "json") {
    // JSON text, so it gets room and a monospace face: these are objects and
    // arrays (an action's field→formula map, a MIME allow-list), not words.
    return (
      <Form.Group className="mb-3" controlId={controlId}>
        <Form.Label>
          {label}
          {field.required && <span className="text-danger"> *</span>}
          {labelHelp}
        </Form.Label>
        <Form.Control
          as="textarea"
          rows={4}
          className="font-monospace"
          value={value}
          required={field.required}
          readOnly={fixed}
          onChange={(e) => onChange(e.target.value)}
          onBlur={onCommit ? () => onCommit(value) : undefined}
        />
        {description}
        {fixedHint ?? <Form.Text muted>JSON.</Form.Text>}
      </Form.Group>
    );
  }
  const problem = patternProblem(field, value);
  return (
    <Form.Group className="mb-3" controlId={controlId}>
      <Form.Label>
        {label}
        {field.required && <span className="text-danger"> *</span>}
        {labelHelp}
      </Form.Label>
      {field.multiline ? (
        // Monospace and selectable-on-focus, because a multi-line setting is
        // something copied in or out (a key, a certificate) far more often than
        // it is typed.
        <Form.Control
          as="textarea"
          rows={3}
          className="font-monospace small"
          value={value}
          required={field.required}
          readOnly={fixed}
          isInvalid={problem !== null}
          onChange={(e) => onChange(e.target.value)}
          onFocus={(e) => e.currentTarget.select()}
          onBlur={onCommit ? () => onCommit(value) : undefined}
        />
      ) : (
        <Form.Control
          type={
            field.secret
              ? "password"
              : field.type === "int" || field.type === "float"
                ? "number"
                : "text"
          }
          step={field.type === "float" ? "any" : undefined}
          // Never the browser's saved sign-in: a settings form with a text box
          // above a password box (Email's username and password) looks like a
          // login to it, and a filled-in admin password is an edit nobody
          // made — one that lights up Apply, and that Apply would save as the
          // SMTP password. `new-password` is the value browsers honour on a
          // password box; `off` keeps the box above it from being filled too.
          autoComplete={field.secret ? "new-password" : "off"}
          value={value}
          required={field.required}
          readOnly={fixed}
          isInvalid={problem !== null}
          onChange={(e) => onChange(e.target.value)}
          // A secret arrives as the sentinel, and the sentinel is what the
          // server reads as "unchanged". Clearing it on focus is what makes
          // *replacing* a key possible: typing into the mask would otherwise
          // produce "••••••••sk-new", which is neither the old key nor the new
          // one. Blurring without typing puts it back, so opening a form and
          // tabbing through it does not silently unset a key.
          onFocus={field.secret ? () => value === SECRET_SENTINEL && onChange("") : undefined}
          onBlur={() => {
            const restored = field.secret && value === "";
            if (restored) onChange(SECRET_SENTINEL);
            onCommit?.(restored ? SECRET_SENTINEL : value);
          }}
          onKeyDown={
            onCommit
              ? (e) => {
                  if (e.key !== "Enter") return;
                  // Saved here, not submitted: the form this sits in may be a
                  // card whose Enter applies *other* settings.
                  e.preventDefault();
                  onCommit(field.secret && value === "" ? SECRET_SENTINEL : value);
                }
              : undefined
          }
        />
      )}
      {problem && <Form.Control.Feedback type="invalid">{problem}</Form.Control.Feedback>}
      {description}
      {fixedHint}
      {field.secret && value === SECRET_SENTINEL && (
        <Form.Text muted><T text="Stored. Type to replace it." /></Form.Text>
      )}
    </Form.Group>
  );
}

/** A whole settings spec rendered as a block of controls. */
export function SettingsFields({
  spec,
  values,
  onChange,
  idPrefix,
  locked = false,
  codeScope,
  extraOptions = {},
  pickerHints = {},
  conditionSpec,
}: {
  spec: FieldSpec[];
  values: Record<string, string>;
  onChange: (name: string, value: string) => void;
  idPrefix?: string;
  /** The thing being configured already exists, so its `create_only` settings
   * are shown but not editable. */
  locked?: boolean;
  /** What a code setting's editor declares in scope (see [`SettingField`]).
   * Ignored by every spec that declares no code setting. */
  codeScope?: CodeScope;
  /** Screen-supplied choices appended to a setting's own, by setting name (see
   * [`SettingField`]). */
  extraOptions?: Record<string, ExtraOption[]>;
  /** Settings that are always drop-downs, by name, each with the sentence shown
   * while it has no choices (see [`SettingField`]). */
  pickerHints?: Record<string, string>;
  /** The settings a field's `show_if` may name, when that is more than `spec`
   * — a form split into cards, whose conditions reach across them. */
  conditionSpec?: readonly FieldSpec[];
}) {
  return (
    <>
      {withSections(spec, (field) => isShown(field, conditionSpec ?? spec, values)).map((item) =>
        item.kind === "heading" ? (
          // A band with an accent bar, so a new group stands out from the
          // settings above it. Bootstrap's theme colours keep it readable in
          // dark mode.
          <h5
            key={item.key}
            className="mt-4 mb-3 px-3 py-2 fs-6 fw-semibold text-body-emphasis bg-body-tertiary border-start border-4 border-primary rounded-end"
          >
            {item.label}
          </h5>
        ) : (
          <SettingField
            key={item.field.name}
            field={item.field}
            value={values[item.field.name] ?? asString(item.field.default)}
            onChange={(v) => onChange(item.field.name, v)}
            idPrefix={idPrefix}
            locked={locked}
            codeScope={codeScope}
            extraOptions={extraOptions[item.field.name]}
            pickerHint={pickerHints[item.field.name]}
          />
        ),
      )}
    </>
  );
}
