-- Skills an owner switched off (Settings -> Skills, `PUT /v1/skills/{name}`): their runs are not
-- told of them and can't read them with the skill tool, unless a run names one itself. A row
-- per switched-off skill; switching it on again deletes the row. Kept when the skill's folder
-- goes, so a skill that comes back stays off.
CREATE TABLE skills_off (
    owner      TEXT NOT NULL,
    name       TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (owner, name)
);
