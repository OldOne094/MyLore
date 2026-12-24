-- Reading logs exported by the user's e-reader, one file per book.
--
-- `reading_session` is one sitting. Its key makes re-reading the same file a
-- no-op. `reading_log` remembers what the last file said for a title, so a
-- status or position the user later changes by hand is not overwritten again by
-- a file that has nothing new to say.

CREATE TABLE reading_session (
  media_id   TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  started_at TEXT NOT NULL,   -- RFC3339, UTC
  seconds    INTEGER NOT NULL CHECK (seconds >= 0),
  chars      INTEGER NOT NULL DEFAULT 0 CHECK (chars >= 0),
  PRIMARY KEY (media_id, started_at)
);
CREATE INDEX idx_reading_session_started_at ON reading_session(started_at);

CREATE TABLE reading_log (
  media_id      TEXT PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
  chapters_read INTEGER NOT NULL,
  status        TEXT NOT NULL,
  synced_at     TEXT NOT NULL
);

-- Every book ever taken from a log. A known book whose title is gone from the
-- library was deleted by the user, so its file must not add it back.
CREATE TABLE reading_log_book (
  source_id TEXT PRIMARY KEY
);
