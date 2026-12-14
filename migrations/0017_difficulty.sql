-- The difficulty a call was routed at, for the Routing tab's distribution. Jev's own calls have none.
ALTER TABLE ledger_entries ADD COLUMN difficulty double precision;
