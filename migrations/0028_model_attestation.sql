-- How cedar verifies the server behind a model before it sends a prompt: 'aci' for an Attested
-- Confidential Inference gateway (src/aci/), checked against the policy this release ships.
-- NULL for an ordinary model server.
ALTER TABLE models ADD COLUMN attestation TEXT;
