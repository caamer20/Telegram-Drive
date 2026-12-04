ALTER TABLE webhook_events ADD COLUMN lease_token TEXT;
ALTER TABLE webhook_events ADD COLUMN lease_expires_at INTEGER;

CREATE TABLE payment_revocations (
    reference_type TEXT NOT NULL CHECK (reference_type IN ('capture', 'order')),
    payment_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY (reference_type, payment_id)
);

CREATE TRIGGER revoke_existing_supporter_purchase
AFTER INSERT ON payment_revocations
BEGIN
    UPDATE entitlements SET status = 'revoked', revoked_at = NEW.recorded_at, revocation_reason = NEW.reason
    WHERE status = 'active' AND (
        (NEW.reference_type = 'capture' AND paypal_capture_id = NEW.payment_id)
        OR (NEW.reference_type = 'order' AND paypal_order_id = NEW.payment_id)
    );
END;

CREATE TRIGGER reconcile_supporter_purchase_on_insert
AFTER INSERT ON entitlements WHEN NEW.status = 'active' AND EXISTS (
    SELECT 1 FROM payment_revocations WHERE
        (reference_type = 'capture' AND payment_id = NEW.paypal_capture_id)
        OR (reference_type = 'order' AND payment_id = NEW.paypal_order_id)
)
BEGIN
    UPDATE entitlements SET status = 'revoked', (revoked_at, revocation_reason) = (
        SELECT recorded_at, reason FROM payment_revocations WHERE
            (reference_type = 'capture' AND payment_id = NEW.paypal_capture_id)
            OR (reference_type = 'order' AND payment_id = NEW.paypal_order_id)
        ORDER BY recorded_at, reference_type LIMIT 1
    ) WHERE id = NEW.id;
END;
