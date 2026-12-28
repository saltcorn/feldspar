// Access records (design §14.13, SM10.5): who read one row, in the row form's
// "Seen by" tab, and which rows one account read, from the users screen, with
// a CSV download for a subject access request and a delete for an erasure.
//
// A record is one account reading one row one way within one hour, so a list
// of a thousand rows is a thousand records and a row opened ten times in an
// hour is one, read ten times.

import { useEffect, useState, type FormEvent } from "react";
import Alert from "react-bootstrap/Alert";
import Badge from "react-bootstrap/Badge";
import Button from "react-bootstrap/Button";
import Col from "react-bootstrap/Col";
import Form from "react-bootstrap/Form";
import Modal from "react-bootstrap/Modal";
import Row from "react-bootstrap/Row";
import Table from "react-bootstrap/Table";

import { api, errorMessage } from "../api";
import {
  lostReads,
  newRowsSeenFilter,
  readerLabel,
  readsNote,
  recordsCsv,
  recordsFilename,
  rowsSeenQuery,
  wayLabel,
  type AccessGap,
  type AccessRecord,
  type SeenBy,
} from "../accessRecords";
import { historyTime } from "../history";
import { T, useT } from "../i18n";

/** How many records a screen asks for at once. */
const LIMIT = 1000;

/** The warning that some reads in the window were not recorded. */
function Incomplete({ gaps }: { gaps: AccessGap[] }) {
  const { t } = useT();
  if (gaps.length === 0) return null;
  return (
    <Alert variant="warning" className="small">
      {t("Incomplete: {lost} reads in {hours} hours were over the recorder's cap and were not recorded.", {
        lost: lostReads(gaps),
        hours: gaps.length,
      })}
    </Alert>
  );
}

function Way({ record }: { record: AccessRecord }) {
  const { t } = useT();
  const reads = readsNote(record.reads);
  return (
    <>
      <Badge bg="secondary-lt">{wayLabel(record.way, t)}</Badge>
      {reads && <span className="text-secondary small ms-1">{reads}</span>}
    </>
  );
}

/** When, as the hour's first and last read. */
function When({ record }: { record: AccessRecord }) {
  const first = historyTime(record.first_at);
  const last = historyTime(record.last_at);
  return <span className="small">{first === last ? first : `${first} – ${last}`}</span>;
}

/** Who has read one row: the row form's "Seen by" tab. */
export function RowSeenBy({ table, id }: { table: string; id: string }) {
  const [seen, setSeen] = useState<SeenBy | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setSeen(null);
    setError(null);
    api
      .getRowSeenBy(table, id, { limit: LIMIT })
      .then((s) => live && setSeen(s))
      .catch((err) => live && setError(errorMessage(err, "Could not load who has seen the row.")));
    return () => {
      live = false;
    };
  }, [table, id]);

  if (error) return <Alert variant="danger">{error}</Alert>;
  if (!seen) return <p className="text-secondary"><T text="Loading…" /></p>;
  return (
    <>
      <Incomplete gaps={seen.incomplete} />
      {seen.records.length === 0 ? (
        <p className="text-secondary"><T text="Nobody has read this row since records were switched on." /></p>
      ) : (
        <Table size="sm" className="mb-0">
          <thead>
            <tr>
              <th><T text="Who" /></th>
              <th><T text="How" /></th>
              <th><T text="When" /></th>
              <th><T text="Route" /></th>
            </tr>
          </thead>
          <tbody>
            {seen.records.map((r) => (
              <tr key={`${r.user_id}-${r.way}-${r.hour}`}>
                <td>{readerLabel(r)}</td>
                <td><Way record={r} /></td>
                <td><When record={r} /></td>
                <td className="small text-secondary">{r.route ?? ""}</td>
              </tr>
            ))}
          </tbody>
        </Table>
      )}
      {seen.records.length >= LIMIT && (
        <p className="text-secondary small mt-2">
          <T text="Showing the newest records only." />
        </p>
      )}
    </>
  );
}

/** The account a "Rows seen" dialog is for. */
export type SeenUser = { id: string; email: string };

/** Which rows one account has read: from the users screen. */
export function RowsSeenDialog({ user, onClose }: { user: SeenUser | null; onClose: () => void }) {
  const { t } = useT();
  const [form, setForm] = useState(newRowsSeenFilter);
  const [seen, setSeen] = useState<SeenBy | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = async (id: string, filter = form) => {
    setBusy(true);
    setError(null);
    try {
      setSeen(await api.listRowsSeen(id, rowsSeenQuery(filter, LIMIT)));
    } catch (err) {
      setSeen(null);
      setError(errorMessage(err, "Could not load the rows seen."));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    const fresh = newRowsSeenFilter();
    setForm(fresh);
    setSeen(null);
    setError(null);
    setNotice(null);
    if (user) void load(user.id, fresh);
    // `load` reads the form; the account is what starts a fresh load.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [user]);

  const filter = (e: FormEvent) => {
    e.preventDefault();
    setNotice(null);
    if (user) void load(user.id);
  };

  const download = () => {
    if (!user || !seen) return;
    const url = URL.createObjectURL(new Blob([recordsCsv(seen.records)], { type: "text/csv;charset=utf-8" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = recordsFilename(user.email || user.id);
    link.click();
    URL.revokeObjectURL(url);
  };

  const remove = async () => {
    if (!user) return;
    const table = form.table.trim();
    const question = table
      ? t("Delete every record of {address} reading rows of {table}? This cannot be undone.", {
          address: user.email,
          table,
        })
      : t("Delete every access record of {address}, in every table? This cannot be undone.", {
          address: user.email,
        });
    if (!window.confirm(question)) return;
    setBusy(true);
    setError(null);
    try {
      const { deleted } = await api.deleteAccessRecords(table ? { user: user.id, table } : { user: user.id });
      setNotice(t("Deleted {count} records.", { count: deleted }));
    } catch (err) {
      setError(errorMessage(err, "Could not delete the records."));
    } finally {
      setBusy(false);
    }
    await load(user.id);
  };

  return (
    <Modal show={user !== null} onHide={onClose} size="xl" scrollable>
      <Modal.Header closeButton>
        <Modal.Title className="h4">{t("Rows seen by {address}", { address: user?.email ?? "" })}</Modal.Title>
      </Modal.Header>
      <Modal.Body>
        <Form onSubmit={filter} className="mb-3">
          <Row className="g-2 align-items-end">
            <Col sm={4}>
              <Form.Group controlId="rows-seen-table">
                <Form.Label><T text="Table" /></Form.Label>
                <Form.Control
                  value={form.table}
                  placeholder={t("Every table")}
                  onChange={(e) => setForm({ ...form, table: e.target.value })}
                />
              </Form.Group>
            </Col>
            <Col sm={3}>
              <Form.Group controlId="rows-seen-since">
                <Form.Label><T text="Since" /></Form.Label>
                <Form.Control
                  type="date"
                  value={form.since}
                  onChange={(e) => setForm({ ...form, since: e.target.value })}
                />
              </Form.Group>
            </Col>
            <Col sm={3}>
              <Form.Group controlId="rows-seen-until">
                <Form.Label><T text="Until" /></Form.Label>
                <Form.Control
                  type="date"
                  value={form.until}
                  onChange={(e) => setForm({ ...form, until: e.target.value })}
                />
              </Form.Group>
            </Col>
            <Col sm={2}>
              <Button type="submit" variant="outline-primary" disabled={busy} className="w-100">
                <T text="Filter" />
              </Button>
            </Col>
          </Row>
        </Form>
        {error && <Alert variant="danger">{error}</Alert>}
        {notice && <Alert variant="success">{notice}</Alert>}
        {seen && <Incomplete gaps={seen.incomplete} />}
        {seen && seen.records.length === 0 && (
          <p className="text-secondary"><T text="No rows read in this window." /></p>
        )}
        {seen && seen.records.length > 0 && (
          <Table size="sm" className="mb-0">
            <thead>
              <tr>
                <th><T text="Table" /></th>
                <th><T text="Row" /></th>
                <th><T text="How" /></th>
                <th><T text="When" /></th>
                <th><T text="Route" /></th>
              </tr>
            </thead>
            <tbody>
              {seen.records.map((r) => (
                <tr key={`${r.table}-${r.row}-${r.way}-${r.hour}`}>
                  <td>{r.table}</td>
                  <td>{r.row}</td>
                  <td><Way record={r} /></td>
                  <td><When record={r} /></td>
                  <td className="small text-secondary">{r.route ?? ""}</td>
                </tr>
              ))}
            </tbody>
          </Table>
        )}
        {seen && seen.records.length >= LIMIT && (
          <p className="text-secondary small mt-2">
            <T text="Showing the newest records only. Narrow the window to see older ones." />
          </p>
        )}
      </Modal.Body>
      <Modal.Footer>
        <Button variant="outline-danger" className="me-auto" disabled={busy} onClick={() => void remove()}>
          <T text="Delete records" />
        </Button>
        <Button variant="outline-secondary" disabled={!seen || seen.records.length === 0} onClick={download}>
          <T text="Download CSV" />
        </Button>
        <Button variant="secondary" onClick={onClose}>
          <T text="Close" />
        </Button>
      </Modal.Footer>
    </Modal>
  );
}
