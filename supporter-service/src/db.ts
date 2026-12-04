import type { CheckoutClaimRow, DeviceRow, EntitlementRow, Env } from './types';

export async function insertCheckoutClaim(
  env: Env,
  claim: Pick<CheckoutClaimRow, 'id' | 'claim_secret_hash' | 'device_public_key' | 'device_key_hash' | 'terms_version' | 'terms_accepted_at' | 'created_at' | 'expires_at'>,
): Promise<void> {
  await env.DB.prepare(`
    INSERT INTO checkout_claims (
      id, claim_secret_hash, device_public_key, device_key_hash, status,
      terms_version, terms_accepted_at, created_at, expires_at
    ) VALUES (?, ?, ?, ?, 'creating', ?, ?, ?, ?)
  `).bind(
    claim.id,
    claim.claim_secret_hash,
    claim.device_public_key,
    claim.device_key_hash,
    claim.terms_version,
    claim.terms_accepted_at,
    claim.created_at,
    claim.expires_at,
  ).run();
}

export async function markCheckoutPending(env: Env, claimId: string, orderId: string, approvalUrl: string): Promise<void> {
  await env.DB.prepare(`
    UPDATE checkout_claims
    SET paypal_order_id = ?, approval_url = ?, status = 'pending', error_code = NULL
    WHERE id = ? AND status = 'creating'
  `).bind(orderId, approvalUrl, claimId).run();
}

export async function markCheckoutFailed(env: Env, claimId: string, errorCode: string): Promise<void> {
  await env.DB.prepare(`
    UPDATE checkout_claims SET status = 'failed', error_code = ?
    WHERE id = ? AND status IN ('creating', 'pending')
  `).bind(errorCode, claimId).run();
}

export async function markCheckoutCancelled(env: Env, claimId: string): Promise<void> {
  await env.DB.prepare(`
    UPDATE checkout_claims SET status = 'cancelled', error_code = NULL
    WHERE id = ? AND status IN ('creating', 'pending')
  `).bind(claimId).run();
}

/** Explicit durable-client acknowledgement; a status GET is never proof of storage. */
export async function acknowledgeCheckoutReceipt(env: Env, claimId: string, acknowledgedAt: number): Promise<void> {
  await env.DB.prepare(`
    UPDATE checkout_claims
    SET recovery_delivered_at = COALESCE(recovery_delivered_at, ?),
        recovery_ciphertext = NULL, recovery_nonce = NULL
    WHERE id = ? AND status = 'completed' AND entitlement_id IS NOT NULL
  `).bind(acknowledgedAt, claimId).run();
}

export async function getCheckoutClaim(env: Env, claimId: string): Promise<CheckoutClaimRow | null> {
  return env.DB.prepare('SELECT * FROM checkout_claims WHERE id = ?').bind(claimId).first<CheckoutClaimRow>();
}

export async function getCheckoutByOrder(env: Env, orderId: string): Promise<CheckoutClaimRow | null> {
  return env.DB.prepare('SELECT * FROM checkout_claims WHERE paypal_order_id = ?').bind(orderId).first<CheckoutClaimRow>();
}

export async function completeCheckout(
  env: Env,
  details: {
    claim: CheckoutClaimRow;
    entitlementId: string;
    captureId: string;
    amount: string;
    currency: string;
    recoveryLookupHash: string;
    recoveryCiphertext: string;
    recoveryNonce: string;
    completedAt: number;
  },
  lease?: WebhookLease,
): Promise<void> {
  if (!details.claim.paypal_order_id) throw new Error('Checkout order is missing');
  // Concurrent status, return, and webhook requests can all observe a paid
  // order. Only one batch can insert its new entitlement and commit its receipt.
  await env.DB.batch([
    env.DB.prepare(`
      INSERT INTO entitlements (
        id, paypal_order_id, paypal_capture_id, status, amount, currency,
        recovery_lookup_hash, terms_version, created_at
      ) SELECT ?, paypal_order_id, ?, 'active', ?, ?, ?, terms_version, ?
      FROM checkout_claims WHERE id = ? AND paypal_order_id = ? AND status <> 'completed'
        AND (? IS NULL OR EXISTS (
          SELECT 1 FROM webhook_events WHERE id = ? AND lease_token = ? AND processed_at IS NULL
        ))
    `).bind(
      details.entitlementId,
      details.captureId,
      details.amount,
      details.currency,
      details.recoveryLookupHash,
      details.completedAt,
      details.claim.id,
      details.claim.paypal_order_id,
      lease?.id ?? null,
      lease?.id ?? null,
      lease?.token ?? null,
    ),
    env.DB.prepare(`
      INSERT INTO entitlement_devices (
        entitlement_id, device_key_hash, device_public_key, activated_at, last_refreshed_at
      ) SELECT id, ?, ?, ?, ? FROM entitlements WHERE id = ? AND status = 'active'
    `).bind(
      details.claim.device_key_hash,
      details.claim.device_public_key,
      details.completedAt,
      details.completedAt,
      details.entitlementId,
    ),
    env.DB.prepare(`
      UPDATE checkout_claims
      SET status = 'completed', completed_at = ?1, entitlement_id = ?2,
          recovery_ciphertext = CASE WHEN entitlements.status = 'active' THEN ?3 END,
          recovery_nonce = CASE WHEN entitlements.status = 'active' THEN ?4 END,
          error_code = NULL, processing_started_at = NULL
      FROM entitlements WHERE checkout_claims.id = ?5 AND entitlements.id = ?2
        AND checkout_claims.status <> 'completed' AND entitlements.paypal_order_id = checkout_claims.paypal_order_id
    `).bind(
      details.completedAt,
      details.entitlementId,
      details.recoveryCiphertext,
      details.recoveryNonce,
      details.claim.id,
    ),
  ]);
}

export async function getEntitlement(env: Env, entitlementId: string): Promise<EntitlementRow | null> {
  return env.DB.prepare('SELECT * FROM entitlements WHERE id = ?').bind(entitlementId).first<EntitlementRow>();
}

export async function findEntitlementByRecoveryHash(env: Env, recoveryHash: string): Promise<EntitlementRow | null> {
  return env.DB.prepare('SELECT * FROM entitlements WHERE recovery_lookup_hash = ?').bind(recoveryHash).first<EntitlementRow>();
}

export async function getDevice(env: Env, entitlementId: string, deviceKeyHash: string): Promise<DeviceRow | null> {
  return env.DB.prepare(`
    SELECT * FROM entitlement_devices WHERE entitlement_id = ? AND device_key_hash = ?
  `).bind(entitlementId, deviceKeyHash).first<DeviceRow>();
}

export async function deviceHasActiveEntitlement(env: Env, entitlementId: string, deviceKeyHash: string): Promise<boolean> {
  return Boolean(await env.DB.prepare(`
    SELECT 1 FROM entitlement_devices d JOIN entitlements e ON d.entitlement_id = e.id
    WHERE e.id = ? AND e.status = 'active' AND d.device_key_hash = ? AND d.revoked_at IS NULL
  `).bind(entitlementId, deviceKeyHash).first());
}

export type DeviceAdmission = 'admitted' | 'limit_reached' | 'entitlement_inactive';

export async function activateDevice(env: Env, entitlementId: string, deviceKeyHash: string, devicePublicKey: string, now: number): Promise<DeviceAdmission> {
  // SQLite serializes this write: the allowance check and admission cannot
  // race another request. Existing active devices remain valid even if an
  // older Worker admitted too many; this repair never removes their access.
  const [admission, entitlement] = await env.DB.batch<{ status: EntitlementRow['status'] }>([
    env.DB.prepare(`
      INSERT INTO entitlement_devices (
        entitlement_id, device_key_hash, device_public_key, activated_at, last_refreshed_at, revoked_at
      )
      SELECT ?1, ?2, ?3, ?4, ?4, NULL
      WHERE EXISTS (
        SELECT 1 FROM entitlements WHERE id = ?1 AND status = 'active'
      ) AND (
        EXISTS (
          SELECT 1 FROM entitlement_devices
          WHERE entitlement_id = ?1 AND device_key_hash = ?2 AND revoked_at IS NULL
        ) OR (
          SELECT COUNT(*) FROM entitlement_devices
          WHERE entitlement_id = ?1 AND revoked_at IS NULL
        ) < ?5
      )
      ON CONFLICT(entitlement_id, device_key_hash) DO UPDATE SET
        device_public_key = excluded.device_public_key,
        last_refreshed_at = excluded.last_refreshed_at,
        revoked_at = NULL
    `).bind(entitlementId, deviceKeyHash, devicePublicKey, now, Number.parseInt(env.MAX_ACTIVE_DEVICES, 10)),
    // Classify a denied write in the same transaction. This read does not
    // decide admission and cannot reopen the count/write race.
    env.DB.prepare('SELECT status FROM entitlements WHERE id = ?').bind(entitlementId),
  ]);
  if (!admission || !entitlement) throw new Error('Device admission result is incomplete');
  if ((admission.meta.changes ?? 0) === 1) return 'admitted';
  return entitlement.results[0]?.status === 'active' ? 'limit_reached' : 'entitlement_inactive';
}

export async function touchDevice(env: Env, entitlementId: string, deviceKeyHash: string, now: number): Promise<void> {
  await env.DB.prepare(`
    UPDATE entitlement_devices SET last_refreshed_at = ?
    WHERE entitlement_id = ? AND device_key_hash = ? AND revoked_at IS NULL
  `).bind(now, entitlementId, deviceKeyHash).run();
}

export async function createChallenge(
  env: Env,
  challengeId: string,
  entitlementId: string,
  deviceKeyHash: string,
  nonceHash: string,
  now: number,
): Promise<void> {
  await env.DB.prepare(`
    INSERT INTO activation_challenges (
      id, entitlement_id, device_key_hash, nonce_hash, created_at, expires_at
    ) VALUES (?, ?, ?, ?, ?, ?)
  `).bind(challengeId, entitlementId, deviceKeyHash, nonceHash, now, now + 300).run();
}

export async function consumeChallenge(
  env: Env,
  challengeId: string,
  entitlementId: string,
  deviceKeyHash: string,
  nonceHash: string,
  now: number,
): Promise<boolean> {
  const result = await env.DB.prepare(`
    UPDATE activation_challenges SET consumed_at = ?
    WHERE id = ? AND entitlement_id = ? AND device_key_hash = ? AND nonce_hash = ?
      AND consumed_at IS NULL AND expires_at >= ?
  `).bind(now, challengeId, entitlementId, deviceKeyHash, nonceHash, now).run();
  return (result.meta.changes ?? 0) === 1;
}

export interface WebhookLease { id: string; token: string }
export interface RevokedPayments { kind: 'capture' | 'order'; ids: string[] }

const WEBHOOK_LEASE_SECONDS = 120;

export async function reserveWebhook(
  env: Env, id: string, eventType: string, now: number, repairUnmatched: boolean,
): Promise<WebhookLease | 'duplicate' | 'busy'> {
  const token = crypto.randomUUID();
  const [acquired, current] = await env.DB.batch<{ processed_at: number | null }>([
    env.DB.prepare(`
      INSERT INTO webhook_events (id, event_type, received_at, lease_token, lease_expires_at)
      VALUES (?1, ?2, ?3, ?4, ?5)
      ON CONFLICT(id) DO UPDATE SET lease_token = excluded.lease_token,
        lease_expires_at = excluded.lease_expires_at, processed_at = NULL, result = NULL
      WHERE event_type = excluded.event_type AND (
        (processed_at IS NULL AND COALESCE(lease_expires_at, received_at + ?6) <= ?3)
        OR (?7 = 1 AND result = 'not_found')
      )
    `).bind(id, eventType, now, token, now + WEBHOOK_LEASE_SECONDS, WEBHOOK_LEASE_SECONDS, repairUnmatched ? 1 : 0),
    env.DB.prepare('SELECT processed_at FROM webhook_events WHERE id = ?').bind(id),
  ]);
  if (acquired?.meta.changes === 1) return { id, token };
  return current?.results[0]?.processed_at != null ? 'duplicate' : 'busy';
}

export async function finishWebhook(env: Env, lease: WebhookLease, result: string, now: number): Promise<void> {
  const written = await env.DB.prepare(`
    UPDATE webhook_events SET processed_at = ?, result = ?, lease_token = NULL, lease_expires_at = NULL
    WHERE id = ? AND lease_token = ? AND processed_at IS NULL
  `).bind(now, result, lease.id, lease.token).run();
  if (written.meta.changes !== 1) throw new Error('WEBHOOK_LEASE_LOST');
}

export async function discardWebhook(env: Env, lease: WebhookLease): Promise<void> {
  await env.DB.prepare('DELETE FROM webhook_events WHERE id = ? AND lease_token = ? AND processed_at IS NULL')
    .bind(lease.id, lease.token).run();
}

export async function recordPaymentReversal(
  env: Env, lease: WebhookLease, payments: RevokedPayments, reason: string, now: number,
): Promise<string> {
  const ids = JSON.stringify(payments.ids);
  // Both statements are fenced by the same lease. The ledger triggers reconcile
  // either arrival order inside the purchase or reversal write transaction.
  const [, finished] = await env.DB.batch<{ result: string }>([
    env.DB.prepare(`
      INSERT OR IGNORE INTO payment_revocations (reference_type, payment_id, reason, recorded_at)
      SELECT ?, value, ?, ? FROM json_each(?) WHERE EXISTS (
        SELECT 1 FROM webhook_events WHERE id = ? AND lease_token = ? AND processed_at IS NULL
      )
    `).bind(payments.kind, reason, now, ids, lease.id, lease.token),
    env.DB.prepare(`
      UPDATE webhook_events SET processed_at = ?1, lease_token = NULL, lease_expires_at = NULL,
        result = CASE WHEN EXISTS (
          SELECT 1 FROM entitlements WHERE status = 'revoked' AND (
            (?2 = 'capture' AND paypal_capture_id IN (SELECT value FROM json_each(?3)))
            OR (?2 = 'order' AND paypal_order_id IN (SELECT value FROM json_each(?3)))
          )
        ) THEN 'revoked' ELSE 'recorded' END
      WHERE id = ?4 AND lease_token = ?5 AND processed_at IS NULL RETURNING result
    `).bind(now, payments.kind, ids, lease.id, lease.token),
  ]);
  const result = finished?.results[0]?.result;
  if (!result) throw new Error('WEBHOOK_LEASE_LOST');
  return result;
}

export async function cleanupExpiredRecords(env: Env, now: number): Promise<void> {
  await env.DB.batch([
    env.DB.prepare(`
      UPDATE checkout_claims SET status = 'expired', approval_url = NULL
      WHERE status IN ('creating', 'pending') AND expires_at < ?
    `).bind(now),
    // Old recovery_delivered_at values only prove that an HTTP response was
    // sent. Keep encrypted delivery material until explicit durable receipt.
    env.DB.prepare(`
      UPDATE checkout_claims SET status = 'pending', processing_started_at = NULL
      WHERE status = 'processing' AND processing_started_at < ?
    `).bind(now - 300),
    env.DB.prepare('DELETE FROM activation_challenges WHERE expires_at < ?').bind(now - 86_400),
  ]);
}
