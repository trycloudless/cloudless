-- Pre-launch waitlist signups from the public marketing site.
--
-- Standalone table: not linked to users, devices or any backup data.
-- One row per normalised email. A repeat signup updates `computer`,
-- `consent_version` and `updated_at` only; `created_at` and all first-touch
-- attribution / client context columns keep their first values.
--
-- Privacy: no IP addresses, cookies or fingerprints are stored. Referrer and
-- landing path are stored without query string or fragment (stripped server-side).
-- All length limits mirror api_types::waitlist constants (defence in depth: the
-- API validates first, the database refuses anything that slips through).
CREATE TABLE waitlist_signups (
    id               UUID        PRIMARY KEY,
    -- Trimmed + lowercased by the API; the CHECK below enforces that.
    email            TEXT        NOT NULL,
    -- Which computer the person wants to back up. 'windows' = notify-me list.
    computer         TEXT        NOT NULL CHECK (computer IN ('mac', 'linux', 'windows')),
    -- Identifier of the form / consent wording the person agreed to (latest submission).
    consent_version  TEXT        NOT NULL,
    -- First-touch attribution (all optional).
    utm_source       TEXT,
    utm_medium       TEXT,
    utm_campaign     TEXT,
    utm_content      TEXT,
    utm_term         TEXT,
    referrer         TEXT,
    landing_path     TEXT,
    -- Optional client context from the first signup.
    user_agent       TEXT,
    language         TEXT,
    -- Signup time (first submission) and last submission time.
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),

    CONSTRAINT waitlist_signups_email_key UNIQUE (email),
    CONSTRAINT waitlist_signups_email_normalised
        CHECK (email = lower(btrim(email)) AND char_length(email) BETWEEN 3 AND 254),
    CONSTRAINT waitlist_signups_consent_version_len
        CHECK (char_length(consent_version) BETWEEN 1 AND 32),
    CONSTRAINT waitlist_signups_utm_len CHECK (
        char_length(utm_source)   <= 256 AND
        char_length(utm_medium)   <= 256 AND
        char_length(utm_campaign) <= 256 AND
        char_length(utm_content)  <= 256 AND
        char_length(utm_term)     <= 256
    ),
    CONSTRAINT waitlist_signups_referrer_len     CHECK (char_length(referrer) <= 2048),
    CONSTRAINT waitlist_signups_landing_path_len CHECK (char_length(landing_path) <= 512),
    CONSTRAINT waitlist_signups_user_agent_len   CHECK (char_length(user_agent) <= 512),
    CONSTRAINT waitlist_signups_language_len     CHECK (char_length(language) <= 35)
);
