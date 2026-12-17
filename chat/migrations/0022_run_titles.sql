-- Agent runs used to be titled "<agent> · Sun 13 Dec 07:30", the time written in the server's
-- (or the agent's) zone, so a device elsewhere showed the wrong clock. A run's time is its
-- conversation's created_at, which clients show in their own zone: drop the suffix.
UPDATE conversations
SET title = substr(title, 1, length(title) - 3 -
    CASE WHEN substr(title, -16) GLOB '[A-Z][a-z][a-z] [0-9][0-9] [A-Z][a-z][a-z] [0-9][0-9]:[0-9][0-9]' THEN 16 ELSE 15 END)
WHERE schedule_id IS NOT NULL
  AND (title GLOB '* · [A-Z][a-z][a-z] [0-9][0-9] [A-Z][a-z][a-z] [0-9][0-9]:[0-9][0-9]'
    OR title GLOB '* · [A-Z][a-z][a-z] [0-9] [A-Z][a-z][a-z] [0-9][0-9]:[0-9][0-9]');
