import {
  acknowledgeCheckoutReceipt,
  activateDevice,
  cleanupExpiredRecords,
  completeCheckout,
  consumeChallenge,
  createChallenge,
  deviceHasActiveEntitlement,
  discardWebhook,
  findEntitlementByRecoveryHash,
  finishWebhook,
  getCheckoutByOrder,
  getCheckoutClaim,
  getDevice,
  getEntitlement,
  insertCheckoutClaim,
  markCheckoutCancelled,
  markCheckoutFailed,
  markCheckoutPending,
  recordPaymentReversal,
  reserveWebhook,
  touchDevice,
  type RevokedPayments,
  type WebhookLease,
} from './db';
import {
  decodeBase64Url,
  decryptRecoveryCode,
  encryptRecoveryCode,
  issueEntitlementToken,
  randomToken,
  recoveryLookupHash,
  sha256,
  signingPublicKey,
  verifyDeviceProof,
  verifyEntitlementToken,
} from './crypto';
import {
  captureAndGetPayPalOrder,
  createPayPalOrder,
  getPayPalOrder,
  validateCompletedOrder,
  verifyPayPalWebhook,
} from './paypal';
import { checkoutResultHtml, supporterTermsHtml } from './terms';
import type { CheckoutClaimRow, EntitlementClaims, Env, PayPalOrder } from './types';

const CHECKOUT_TTL_SECONDS = 30 * 60;
const JSON_HEADERS = { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' };
const SECURITY_HEADERS = {
  'content-security-policy': "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
  'referrer-policy': 'no-referrer',
  'x-content-type-options': 'nosniff',
  'x-frame-options': 'DENY',
};

interface WorkerExecutionContext {
  waitUntil(promise: Promise<unknown>): void;
}

interface CheckoutRequest {
  device_public_key?: unknown;
  terms_version?: unknown;
  terms_accepted?: unknown;
  app_version?: unknown;
  platform?: unknown;
}

interface ActivationRequest {
  recovery_code?: unknown;
  device_public_key?: unknown;
  terms_version?: unknown;
  terms_accepted?: unknown;
}

interface RefreshRequest {
  entitlement_token?: unknown;
  challenge_id?: unknown;
  nonce?: unknown;
  signature?: unknown;
}

interface PayPalWebhookEvent {
  id?: unknown;
  event_type?: unknown;
  resource_type?: unknown;
  resource?: Record<string, unknown>;
}

function nowSeconds(): number {
  return Math.floor(Date.now() / 1000);
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { ...JSON_HEADERS, ...SECURITY_HEADERS } });
}

function html(body: string, status = 200): Response {
  return new Response(body, {
    status,
    headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store', ...SECURITY_HEADERS },
  });
}

function errorResponse(code: string, status: number, message: string): Response {
  return json({ error: { code, message } }, status);
}

const MAX_API_BODY_BYTES = 16_384;
const MAX_WEBHOOK_BODY_BYTES = 262_144;

async function readBoundedText(request: Request, maxBytes: number): Promise<string> {
  if (!request.headers.get('content-type')?.toLowerCase().startsWith('application/json')) {
    throw new Error('CONTENT_TYPE_REQUIRED');
  }
  if (Number(request.headers.get('content-length')) > maxBytes) throw new Error('PAYLOAD_TOO_LARGE');
  const reader = request.body?.getReader();
  if (!reader) return '';
  const bytes = new Uint8Array(maxBytes);
  let length = 0;
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      if (value.byteLength > maxBytes - length) {
        void reader.cancel().catch(() => {});
        throw new Error('PAYLOAD_TOO_LARGE');
      }
      bytes.set(value, length);
      length += value.byteLength;
    }
  } finally {
    reader.releaseLock();
  }
  // Decode once so split UTF-8 code points and raw webhook JSON survive intact.
  return new TextDecoder().decode(bytes.subarray(0, length));
}

async function readJson<T>(request: Request): Promise<T> {
  return JSON.parse(await readBoundedText(request, MAX_API_BODY_BYTES)) as T;
}

async function readRawJson<T>(request: Request): Promise<{ raw: string; parsed: T }> {
  const raw = await readBoundedText(request, MAX_WEBHOOK_BODY_BYTES);
  return { raw, parsed: JSON.parse(raw) as T };
}

function validDevicePublicKey(value: unknown): value is string {
  if (typeof value !== 'string') return false;
  try {
    return decodeBase64Url(value).byteLength === 32;
  } catch {
    return false;
  }
}

function acceptedCurrentTerms(env: Env, version: unknown, accepted: unknown): boolean {
  return accepted === true && version === env.TERMS_VERSION;
}

function bearerToken(request: Request): string | null {
  const header = request.headers.get('authorization');
  return header?.startsWith('Bearer ') ? header.slice(7) : null;
}

async function authorizeClaim(request: Request, claim: CheckoutClaimRow): Promise<boolean> {
  const secret = bearerToken(request);
  if (secret === null) return false;
  const encoder = new TextEncoder();
  const actual = encoder.encode(await sha256(secret));
  const expected = encoder.encode(claim.claim_secret_hash);
  // Workerd extends the standard WebWorker SubtleCrypto interface.
  if (!('timingSafeEqual' in crypto.subtle) || typeof crypto.subtle.timingSafeEqual !== 'function') {
    throw new Error('TIMING_SAFE_COMPARISON_UNAVAILABLE');
  }
  return actual.byteLength === expected.byteLength && crypto.subtle.timingSafeEqual(actual, expected) === true;
}

function entitlementClaims(env: Env, entitlementId: string, deviceKeyHash: string, termsVersion: string): EntitlementClaims {
  const issuedAt = nowSeconds();
  const ttl = Number.parseInt(env.ENTITLEMENT_TTL_DAYS, 10) * 86_400;
  const grace = Number.parseInt(env.OFFLINE_GRACE_DAYS, 10) * 86_400;
  return {
    iss: 'telegram-drive-supporter',
    aud: 'telegram-drive-desktop',
    entitlement_id: entitlementId,
    device_key_hash: deviceKeyHash,
    terms_version: termsVersion,
    issued_at: issuedAt,
    expires_at: issuedAt + ttl,
    offline_until: issuedAt + ttl + grace,
  };
}

async function issueActiveToken(env: Env, entitlementId: string, deviceKeyHash: string): Promise<string> {
  const entitlement = await getEntitlement(env, entitlementId);
  if (!entitlement || entitlement.status !== 'active') {
    throw new Error('ENTITLEMENT_NOT_ACTIVE');
  }
  const token = await issueEntitlementToken(env, entitlementClaims(env, entitlement.id, deviceKeyHash, entitlement.terms_version));
  if (!await deviceHasActiveEntitlement(env, entitlement.id, deviceKeyHash)) throw new Error('ENTITLEMENT_NOT_ACTIVE');
  return token;
}

function recoveryCode(): string {
  const characters = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';
  const bytes = crypto.getRandomValues(new Uint8Array(20));
  const value = Array.from(bytes, byte => characters[byte % characters.length]).join('');
  return value.match(/.{1,5}/g)?.join('-') ?? value;
}

function normalizedRecoveryCode(value: string): string {
  return value.toUpperCase().replace(/[^A-Z2-9]/g, '');
}

async function finalizePaidOrder(env: Env, claim: CheckoutClaimRow, order: PayPalOrder, lease?: WebhookLease): Promise<CheckoutClaimRow> {
  if (claim.status === 'completed') return claim;
  if (!claim.paypal_order_id || order.id !== claim.paypal_order_id) throw new Error('ORDER_MISMATCH');
  const capture = validateCompletedOrder(env, order, claim.id);
  const code = recoveryCode();
  const encrypted = await encryptRecoveryCode(env, code);
  await completeCheckout(env, {
    claim, entitlementId: crypto.randomUUID(), captureId: capture.id,
    amount: capture.amount.value, currency: capture.amount.currency_code,
    recoveryLookupHash: await recoveryLookupHash(env, normalizedRecoveryCode(code)),
    recoveryCiphertext: encrypted.ciphertext, recoveryNonce: encrypted.nonce, completedAt: nowSeconds(),
  }, lease);
  const completed = await getCheckoutClaim(env, claim.id);
  if (!completed || completed.status !== 'completed') throw new Error('CHECKOUT_FINALIZATION_FAILED');
  return completed;
}

async function beginCheckout(request: Request, env: Env): Promise<Response> {
  const body = await readJson<CheckoutRequest>(request);
  if (!validDevicePublicKey(body.device_public_key)) {
    return errorResponse('INVALID_DEVICE_KEY', 400, 'A valid supporter device key is required.');
  }
  if (!acceptedCurrentTerms(env, body.terms_version, body.terms_accepted)) {
    return errorResponse('TERMS_NOT_ACCEPTED', 400, 'Accept the current supporter terms before continuing.');
  }

  const createdAt = nowSeconds();
  const claimId = crypto.randomUUID();
  const claimSecret = randomToken();
  await insertCheckoutClaim(env, {
    id: claimId,
    claim_secret_hash: await sha256(claimSecret),
    device_public_key: body.device_public_key,
    device_key_hash: await sha256(body.device_public_key),
    terms_version: env.TERMS_VERSION,
    terms_accepted_at: createdAt,
    created_at: createdAt,
    expires_at: createdAt + CHECKOUT_TTL_SECONDS,
  });

  try {
    const { order, approvalUrl } = await createPayPalOrder(env, claimId);
    await markCheckoutPending(env, claimId, order.id, approvalUrl);
    return json({
      claim_id: claimId,
      claim_secret: claimSecret,
      approval_url: approvalUrl,
      expires_at: createdAt + CHECKOUT_TTL_SECONDS,
    }, 201);
  } catch (error) {
    await markCheckoutFailed(env, claimId, 'PAYPAL_ORDER_FAILED');
    console.error('Unable to create PayPal order', error);
    return errorResponse('PAYMENT_SERVICE_UNAVAILABLE', 503, 'PayPal checkout is temporarily unavailable. No payment was taken.');
  }
}

async function checkoutStatus(request: Request, env: Env, claimId: string): Promise<Response> {
  let claim = await getCheckoutClaim(env, claimId);
  if (!claim || !await authorizeClaim(request, claim)) return errorResponse('CLAIM_NOT_FOUND', 404, 'Checkout not found.');
  let approvalUrl: string | undefined;
  if (claim.status !== 'completed' && claim.paypal_order_id) {
    // Recover a completed original order even when a webhook/return arrived
    // late. Polling reads its outcome and never captures or creates a charge.
    try {
      const order = await getPayPalOrder(env, claim.paypal_order_id);
      if (order.id !== claim.paypal_order_id) throw new Error('ORDER_MISMATCH');
      if (order.status === 'COMPLETED') claim = await finalizePaidOrder(env, claim, order);
      else if (verifiedUnpaidOrder(env, claim, order)) {
        return json({ status: 'expired', claim_id: claim.id, unpaid_final: true });
      } else {
        approvalUrl = resumableApprovalUrl(env, claim, order);
      }
    } catch {
      // A missing/temporarily unavailable provider response is unresolved.
      return json({ status: 'pending', claim_id: claim.id, unpaid_final: false, error_code: 'PAYMENT_VERIFICATION_PENDING', expires_at: claim.expires_at });
    }
  }
  if (claim.status !== 'completed' || !claim.entitlement_id) {
    return json({ status: 'pending', claim_id: claim.id, unpaid_final: false, error_code: claim.error_code, expires_at: claim.expires_at, approval_url: approvalUrl });
  }

  let code: string | undefined;
  if (claim.recovery_ciphertext && claim.recovery_nonce) {
    code = await decryptRecoveryCode(env, claim.recovery_ciphertext, claim.recovery_nonce);
  }
  const token = await issueActiveToken(env, claim.entitlement_id, claim.device_key_hash);
  return json({ status: 'completed', claim_id: claim.id, entitlement_token: token, recovery_code: code });
}

function safeApprovalUrl(value: string): boolean {
  try { const url = new URL(value); return url.protocol === 'https:' && (url.hostname === 'paypal.com' || url.hostname.endsWith('.paypal.com')) && !url.username && !url.password; }
  catch { return false; }
}

/** Provider identity and empty payment history are required before offering
 * another approval action or treating an original order as definitively unpaid.
 * An application timeout and a matching order ID alone are insufficient. */
function matchesOriginalUnpaidOrder(env: Env, claim: CheckoutClaimRow, order: PayPalOrder): boolean {
  if (order.id !== claim.paypal_order_id || !Array.isArray(order.purchase_units) || order.purchase_units.length !== 1) return false;
  const unit = order.purchase_units[0];
  if (!unit) return false;
  // The full Orders representation makes payment collections optional.
  // Malformed collections or any reported history are never treated as empty.
  const payments: unknown = unit.payments;
  if (payments !== undefined && (!payments || typeof payments !== 'object' || Array.isArray(payments))) return false;
  if (payments) {
    for (const kind of ['captures', 'refunds', 'authorizations']) {
      const history = (payments as Record<string, unknown>)[kind];
      if (history !== undefined && (!Array.isArray(history) || history.length !== 0)) return false;
    }
  }
  return unit.custom_id === claim.id && unit.payee?.merchant_id === env.PAYPAL_MERCHANT_ID
    && unit.amount?.currency_code === env.SUPPORTER_CURRENCY && unit.amount.value === env.SUPPORTER_PRICE;
}

export function verifiedUnpaidOrder(env: Env, claim: CheckoutClaimRow, order: PayPalOrder): boolean {
  return order.status === 'VOIDED' && matchesOriginalUnpaidOrder(env, claim, order);
}

function resumableApprovalUrl(env: Env, claim: CheckoutClaimRow, order: PayPalOrder): string | undefined {
  if (!['CREATED', 'APPROVED', 'PAYER_ACTION_REQUIRED'].includes(order.status)
    || !matchesOriginalUnpaidOrder(env, claim, order) || !Array.isArray(order.links)) return undefined;
  return order.links.find(link => link && ['approve', 'payer-action'].includes(link.rel) && safeApprovalUrl(link.href))?.href;
}

async function acknowledgeCheckout(request: Request, env: Env, claimId: string): Promise<Response> {
  const claim = await getCheckoutClaim(env, claimId);
  if (!claim || !await authorizeClaim(request, claim)) return errorResponse('CLAIM_NOT_FOUND', 404, 'Checkout not found.');
  if (claim.status !== 'completed' || !claim.entitlement_id) return errorResponse('CHECKOUT_UNRESOLVED', 409, 'Payment verification has not completed.');
  await acknowledgeCheckoutReceipt(env, claimId, nowSeconds());
  return json({ status: 'acknowledged' });
}

async function handleCheckoutReturn(url: URL, env: Env): Promise<Response> {
  const claimId = url.searchParams.get('claim');
  const orderId = url.searchParams.get('token');
  if (!claimId || !orderId) return html(checkoutResultHtml('Checkout could not be verified', 'The payment return link is incomplete. No activation was performed.', false), 400);
  const claim = await getCheckoutClaim(env, claimId);
  if (!claim || claim.paypal_order_id !== orderId) return html(checkoutResultHtml('Checkout could not be verified', 'The payment did not match this activation request.', false), 400);
  try {
    const completed = claim.status === 'completed' ? claim : await finalizePaidOrder(env, claim, await captureAndGetPayPalOrder(env, orderId));
    if (!completed.entitlement_id || (await getEntitlement(env, completed.entitlement_id))?.status !== 'active') {
      return html(checkoutResultHtml('Supporter activation unavailable', 'This payment has been reversed. Return to Telegram Drive or contact support about the original purchase.', false), 403);
    }
    return html(checkoutResultHtml('Supporter activation confirmed', 'Your payment was verified. Return to Telegram Drive to finish activation and save your recovery code.', true));
  } catch (error) {
    console.error('Unable to complete checkout', error);
    return html(checkoutResultHtml('Activation is still pending', 'Telegram Drive could not verify the completed payment yet. Return to the app and retry; do not submit another payment.', false), 502);
  }
}

async function activateWithRecovery(request: Request, env: Env): Promise<Response> {
  const body = await readJson<ActivationRequest>(request);
  if (typeof body.recovery_code !== 'string' || !validDevicePublicKey(body.device_public_key)) {
    return errorResponse('INVALID_ACTIVATION', 400, 'A recovery code and valid device key are required.');
  }
  if (!acceptedCurrentTerms(env, body.terms_version, body.terms_accepted)) {
    return errorResponse('TERMS_NOT_ACCEPTED', 400, 'Accept the current supporter terms before activating a new device.');
  }
  const lookupHash = await recoveryLookupHash(env, normalizedRecoveryCode(body.recovery_code));
  const entitlement = await findEntitlementByRecoveryHash(env, lookupHash);
  if (!entitlement || entitlement.status !== 'active') return errorResponse('RECOVERY_CODE_INVALID', 404, 'Recovery code is invalid or the entitlement is no longer active.');

  const deviceKeyHash = await sha256(body.device_public_key);
  const admission = await activateDevice(env, entitlement.id, deviceKeyHash, body.device_public_key, nowSeconds());
  if (admission === 'entitlement_inactive') {
    return errorResponse('RECOVERY_CODE_INVALID', 404, 'Recovery code is invalid or the entitlement is no longer active.');
  }
  if (admission === 'limit_reached') {
    return errorResponse('DEVICE_LIMIT_REACHED', 409, `This purchase is already active on ${env.MAX_ACTIVE_DEVICES} devices.`);
  }
  return json({ entitlement_token: await issueActiveToken(env, entitlement.id, deviceKeyHash) });
}

async function createRefreshChallenge(request: Request, env: Env): Promise<Response> {
  const token = bearerToken(request);
  if (!token) return errorResponse('TOKEN_REQUIRED', 401, 'An entitlement token is required.');
  const claims = await verifyEntitlementToken(env, token);
  const entitlement = await getEntitlement(env, claims.entitlement_id);
  const device = await getDevice(env, claims.entitlement_id, claims.device_key_hash);
  if (!entitlement || entitlement.status !== 'active' || !device || device.revoked_at !== null) {
    return errorResponse('ENTITLEMENT_NOT_ACTIVE', 403, 'The entitlement or this device is no longer active.');
  }
  const challengeId = crypto.randomUUID();
  const nonce = randomToken();
  await createChallenge(env, challengeId, claims.entitlement_id, claims.device_key_hash, await sha256(nonce), nowSeconds());
  return json({ challenge_id: challengeId, nonce, expires_at: nowSeconds() + 300 });
}

async function refreshEntitlement(request: Request, env: Env): Promise<Response> {
  const body = await readJson<RefreshRequest>(request);
  if (typeof body.entitlement_token !== 'string' || typeof body.challenge_id !== 'string' || typeof body.nonce !== 'string' || typeof body.signature !== 'string') {
    return errorResponse('INVALID_REFRESH', 400, 'The refresh proof is incomplete.');
  }
  const claims = await verifyEntitlementToken(env, body.entitlement_token);
  const device = await getDevice(env, claims.entitlement_id, claims.device_key_hash);
  if (!device || device.revoked_at !== null) return errorResponse('DEVICE_NOT_ACTIVE', 403, 'This device is not active.');
  const message = `telegram-drive-supporter-refresh:${body.challenge_id}:${body.nonce}`;
  if (!await verifyDeviceProof(device.device_public_key, message, body.signature)) {
    return errorResponse('DEVICE_PROOF_INVALID', 403, 'The device proof is invalid.');
  }
  const consumed = await consumeChallenge(env, body.challenge_id, claims.entitlement_id, claims.device_key_hash, await sha256(body.nonce), nowSeconds());
  if (!consumed) return errorResponse('CHALLENGE_INVALID', 409, 'The refresh challenge expired or was already used.');
  await touchDevice(env, claims.entitlement_id, claims.device_key_hash, nowSeconds());
  return json({ entitlement_token: await issueActiveToken(env, claims.entitlement_id, claims.device_key_hash) });
}

function linkedPaymentId(resource: Record<string, unknown>, path: RegExp): string | undefined {
  const links = resource.links as Array<{ href?: unknown }> | undefined;
  for (const link of links ?? []) {
    if (typeof link.href !== 'string') continue;
    const match = link.href.match(path);
    if (match?.[1]) return match[1];
  }
  return undefined;
}

export function relatedPaymentIds(resource: Record<string, unknown> | undefined): { captureId?: string; orderId?: string } {
  if (!resource) return {};
  const supplementary = resource.supplementary_data as { related_ids?: { capture_id?: unknown; order_id?: unknown } } | undefined;
  const transactions = resource.disputed_transactions as Array<{ seller_transaction_id?: unknown }> | undefined;
  const disputedCaptureId = transactions?.find(transaction => typeof transaction.seller_transaction_id === 'string')?.seller_transaction_id;
  const linkedCaptureId = linkedPaymentId(resource, /\/v2\/payments\/captures\/([A-Z0-9]+)(?:$|[/?#])/i);
  const linkedOrderId = linkedPaymentId(resource, /\/v2\/checkout\/orders\/([A-Z0-9]+)(?:$|[/?#])/i);
  const captureId = typeof supplementary?.related_ids?.capture_id === 'string'
    ? supplementary.related_ids.capture_id
    : typeof disputedCaptureId === 'string' ? disputedCaptureId
    : linkedCaptureId;
  const orderId = typeof supplementary?.related_ids?.order_id === 'string'
    ? supplementary.related_ids.order_id
    : linkedOrderId;
  return { captureId, orderId };
}

export function disputeRevokesAccess(resource: Record<string, unknown> | undefined): boolean {
  const outcome = (resource?.dispute_outcome as { outcome_code?: unknown } | undefined)?.outcome_code;
  return typeof outcome === 'string' && [
    'RESOLVED_BUYER_FAVOUR',
    'RESOLVED_BUYER_FAVOR',
    'ACCEPTED',
  ].includes(outcome);
}

function reversalReferences(event: PayPalWebhookEvent): RevokedPayments | null {
  const dispute = event.event_type === 'CUSTOMER.DISPUTE.RESOLVED' && disputeRevokesAccess(event.resource);
  if (!dispute && event.event_type !== 'PAYMENT.CAPTURE.REFUNDED' && event.event_type !== 'PAYMENT.CAPTURE.REVERSED') return null;
  const resource = event.resource;
  if (dispute && Array.isArray(resource?.disputed_transactions)) {
    const ids = resource.disputed_transactions.map(transaction => transaction?.seller_transaction_id)
      .filter((id): id is string => typeof id === 'string' && id.length > 0);
    if (ids.length) return { kind: 'capture', ids };
  }
  const { captureId, orderId } = relatedPaymentIds(resource);
  if (captureId) return { kind: 'capture', ids: [captureId] };
  // A refund's own resource ID may identify the refund rather than the capture.
  const captureResource = event.resource_type === 'capture' || event.event_type === 'PAYMENT.CAPTURE.REVERSED'
    || resource?.status === 'REFUNDED' || resource?.status === 'PARTIALLY_REFUNDED';
  if (captureResource && typeof resource?.id === 'string' && resource.id) return { kind: 'capture', ids: [resource.id] };
  if (orderId) return { kind: 'order', ids: [orderId] };
  throw new Error('REVERSAL_PAYMENT_REFERENCE_MISSING');
}

async function processWebhook(request: Request, env: Env): Promise<Response> {
  const { raw, parsed } = await readRawJson<unknown>(request);
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    return errorResponse('INVALID_WEBHOOK', 400, 'Invalid webhook payload.');
  }
  const event = parsed as PayPalWebhookEvent;
  if (typeof event.id !== 'string' || typeof event.event_type !== 'string') return errorResponse('INVALID_WEBHOOK', 400, 'Invalid webhook payload.');
  const verification = await verifyPayPalWebhook(env, request.headers, raw);
  if (verification.status === 'invalid') return errorResponse('WEBHOOK_NOT_VERIFIED', 401, 'Webhook signature is invalid.');
  if (verification.status === 'unavailable') {
    return errorResponse('WEBHOOK_VERIFICATION_UNAVAILABLE', 503, 'PayPal verification is temporarily unavailable. Webhook delivery should be retried.');
  }
  const references = reversalReferences(event);
  const lease = await reserveWebhook(env, event.id, event.event_type, nowSeconds(), references !== null);
  if (lease === 'duplicate') return json({ status: 'duplicate' });
  if (lease === 'busy') return errorResponse('WEBHOOK_PROCESSING_IN_PROGRESS', 503, 'A verified delivery is being processed. Retry delivery.');

  let result = 'ignored';
  try {
    if (references) {
      result = await recordPaymentReversal(env, lease, references, event.event_type.toLowerCase().replaceAll('.', '_'), nowSeconds());
      return json({ status: result });
    }
    if (event.event_type === 'CHECKOUT.ORDER.APPROVED' || event.event_type === 'PAYMENT.CAPTURE.COMPLETED') {
      const approved = event.event_type === 'CHECKOUT.ORDER.APPROVED';
      const orderId = approved ? event.resource?.id : relatedPaymentIds(event.resource).orderId;
      if (typeof orderId !== 'string' || !orderId) throw new Error('PAYMENT_ORDER_REFERENCE_MISSING');
      const claim = await getCheckoutByOrder(env, orderId);
      if (claim) {
        let completed = claim;
        if (claim.status !== 'completed') {
          const order = approved ? await captureAndGetPayPalOrder(env, orderId) : await getPayPalOrder(env, orderId);
          completed = await finalizePaidOrder(env, claim, order, lease);
          result = 'activated';
        }
        if (!completed.entitlement_id) throw new Error('CHECKOUT_FINALIZATION_FAILED');
        if ((await getEntitlement(env, completed.entitlement_id))?.status === 'revoked') result = 'revoked';
      }
    }
    await finishWebhook(env, lease, result, nowSeconds());
    return json({ status: result });
  } catch (error) {
    console.error('Webhook processing failed', event.id, error);
    await discardWebhook(env, lease);
    return errorResponse('WEBHOOK_PROCESSING_FAILED', 500, 'Webhook will be retried.');
  }
}

function limiterFor(path: string, env: Env) {
  switch (path) {
    case '/v1/checkout': return env.CHECKOUT_LIMITER;
    case '/v1/activate': return env.ACTIVATE_LIMITER;
    case '/v1/challenge':
    case '/v1/refresh': return env.REFRESH_LIMITER;
  }
}

async function route(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  const limiter = request.method === 'POST' ? limiterFor(url.pathname, env) : undefined;
  if (limiter) {
    // Cloudflare supplies this address. Never persist it to D1 or log it.
    const key = request.headers.get('CF-Connecting-IP') || 'unknown';
    if (!(await limiter.limit({ key })).success) {
      return errorResponse('RATE_LIMITED', 429, 'Too many requests. Try again shortly.');
    }
  }
  if (request.method === 'GET' && url.pathname === '/health') {
    return json({
      status: 'ok',
      terms_version: env.TERMS_VERSION,
      price: env.SUPPORTER_PRICE,
      currency: env.SUPPORTER_CURRENCY,
      max_active_devices: Number.parseInt(env.MAX_ACTIVE_DEVICES, 10),
      entitlement_public_key: signingPublicKey(env),
    });
  }
  if (request.method === 'GET' && url.pathname === '/terms') return html(supporterTermsHtml(env));
  if (request.method === 'POST' && url.pathname === '/v1/checkout') return beginCheckout(request, env);
  const statusMatch = request.method === 'GET' ? url.pathname.match(/^\/v1\/checkout\/([0-9a-f-]+)\/status$/i) : null;
  if (statusMatch?.[1]) return checkoutStatus(request, env, statusMatch[1]);
  const acknowledgeMatch = request.method === 'POST' ? url.pathname.match(/^\/v1\/checkout\/([0-9a-f-]+)\/acknowledge$/i) : null;
  if (acknowledgeMatch?.[1]) return acknowledgeCheckout(request, env, acknowledgeMatch[1]);
  if (request.method === 'GET' && url.pathname === '/checkout/return') return handleCheckoutReturn(url, env);
  if (request.method === 'GET' && url.pathname === '/checkout/cancel') {
    const claimId = url.searchParams.get('claim');
    if (claimId) await markCheckoutCancelled(env, claimId);
    // This link can be reopened after payment. Keep the response independent of claim state.
    return html(checkoutResultHtml('Return to Telegram Drive', 'Check your payment status in Telegram Drive. If you already paid, do not pay again.', false));
  }
  if (request.method === 'POST' && url.pathname === '/v1/activate') return activateWithRecovery(request, env);
  if (request.method === 'POST' && url.pathname === '/v1/challenge') return createRefreshChallenge(request, env);
  if (request.method === 'POST' && url.pathname === '/v1/refresh') return refreshEntitlement(request, env);
  if (request.method === 'POST' && url.pathname === '/v1/paypal/webhook') return processWebhook(request, env);
  return errorResponse('NOT_FOUND', 404, 'Endpoint not found.');
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    try {
      return await route(request, env);
    } catch (error) {
      const code = error instanceof Error ? error.message : 'UNKNOWN_ERROR';
      if (code === 'PAYLOAD_TOO_LARGE') return errorResponse(code, 413, 'Request body is too large.');
      if (code === 'CONTENT_TYPE_REQUIRED') return errorResponse(code, 415, 'Content-Type must be application/json.');
      if (code === 'ENTITLEMENT_NOT_ACTIVE') return errorResponse(code, 403, 'This entitlement or device is no longer active.');
      if (error instanceof SyntaxError) return errorResponse('INVALID_JSON', 400, 'Request body is not valid JSON.');
      console.error('Unhandled supporter service error', error);
      return errorResponse('INTERNAL_ERROR', 500, 'The supporter service could not complete the request.');
    }
  },
  async scheduled(_event: ScheduledEvent, env: Env, context: WorkerExecutionContext): Promise<void> {
    context.waitUntil(cleanupExpiredRecords(env, nowSeconds()));
  },
};
