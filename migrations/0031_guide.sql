-- A run that shows the user how to do something on their own computer instead of doing it
-- (`guide` on `POST /v1/runs`, see "Showing the user how" in the README): its `computer` tool
-- only looks at the screen and points. Not inherited by a continuation.
ALTER TABLE runs ADD COLUMN guide INTEGER NOT NULL DEFAULT 0;
