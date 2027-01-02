-- Additive, opt-in long-term reader record. Never holds answers.
CREATE TABLE IF NOT EXISTS reading_record_settings (
    owner TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS reading_concept_mastery (
    owner TEXT NOT NULL,
    concept_id TEXT NOT NULL,
    state TEXT NOT NULL,
    evidence_count INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (owner, concept_id)
);
