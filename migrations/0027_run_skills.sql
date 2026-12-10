-- Skills a run named (`skills` on `POST /v1/runs`, see src/skills.rs): a JSON array of skill
-- names whose instructions are in the run's system prompt from the start. NULL means none; a
-- continuation inherits its parent's.
ALTER TABLE runs ADD COLUMN skills TEXT;
