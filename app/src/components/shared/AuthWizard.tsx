import { signInErrorKey } from './auth/signInError';
import { AccountScope, usesLegacyStore } from '../../context/AccountScope';
import { useConfirm } from '../../context/ConfirmContext';
import { toast } from 'sonner';
import { lazy, Suspense, useContext, useState, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { motion } from "framer-motion";
import { useMotionPolicy } from "../../context/MotionContext";
import { ShieldCheck, Sun, Moon, ExternalLink, X, Heart } from "lucide-react";
import { load } from '@tauri-apps/plugin-store';
import { useTheme } from '../../context/ThemeContext';
import { open } from '@tauri-apps/plugin-shell';
import {
    AuthCodeStep,
    AuthMethodStep,
    AuthPasswordStep,
    AuthSetupStep,
    type AuthStep,
    type CodeRequestResult,
} from './auth/AuthSteps';

import { Trans, useTranslation } from "react-i18next";
import i18n from '../../i18n';

type QrResult =
    | { status: 'pending'; url?: string; attempt?: number }
    | { status: 'authorized' | 'expired' }
    | { status: 'password_required'; hint?: string | null };

type QrReply = QrResult | string | { success: boolean; next_step?: string };

function qrResult(reply: QrReply): QrResult {
    if (typeof reply === 'string') {
        return reply === '__authorized__' ? { status: 'authorized' } : { status: 'pending', url: reply };
    }
    if ('status' in reply) return reply;
    if (reply.next_step === 'password') return { status: 'password_required' };
    return reply.success ? { status: 'authorized' } : { status: 'pending' };
}

const AccountTrigger = lazy(() => import('../desktop/dashboard/AccountTrigger').then(m => ({default: m.AccountTrigger})));
const OfflineFileRecovery = lazy(() => import('./OfflineFileRecovery'));

function AuthThemeToggle() {
    useTranslation();
    const { theme, toggleTheme } = useTheme();
    return (
        <button
            onClick={toggleTheme}
            className="quiet-control absolute end-4 top-[calc(1rem+env(safe-area-inset-top,24px))] z-10 flex h-9 w-9 items-center justify-center border border-app-border bg-app-surface-raised text-app-text-secondary shadow-[var(--shadow-raised)] hover:text-app-text"
            title={theme === 'dark' ? i18n.t("common.switch_light") : i18n.t("common.switch_dark")}
            aria-label={theme === 'dark' ? i18n.t("common.switch_light") : i18n.t("common.switch_dark")}
        >
            {theme === 'dark' ? (
                <Sun className="h-4 w-4" />
            ) : (
                <Moon className="h-4 w-4" />
            )}
        </button>
    );
}
export function AuthWizard({ onLogin }: { onLogin: () => void }) {
    const { t } = useTranslation();
    const { reducedMotion, transition } = useMotionPolicy();
    const profiles = useContext(AccountScope);
    const { confirm } = useConfirm();
    const signOut = async () => {
        if (!await confirm({ title: t('common.sign_out'), message: t('accounts.sign_out'), confirmText: t('common.sign_out'), variant: 'danger' })) return;
        try {
            const outcome = await invoke<{ remote_session_revoked: boolean }>('cmd_logout');
            if (!outcome.remote_session_revoked) toast.warning(t('common.signout_remote_unconfirmed'));
        } catch {
            toast.error(t('common.operation_failed'));
        }
    };
    const isBrowser = typeof window !== 'undefined' && !('__TAURI_INTERNALS__' in window);

    if (isBrowser) {
        return (
            <div className="auth-gradient flex h-full items-center justify-center p-6 text-center text-app-text">
              <div className="quiet-raised max-w-md p-6">
                <div className="mx-auto mb-4 flex h-12 w-12 items-center justify-center rounded-container bg-app-danger/10">
                    <ShieldCheck className="h-6 w-6 text-app-danger" />
                </div>
                <h1 className="text-app-title font-semibold text-app-text">{t('auth.desktop_required')}</h1>
                <p className="mx-auto mt-2 max-w-sm text-ui leading-relaxed text-app-text-secondary">
                    {t('auth.desktop_required_desc')}
                </p>
                <div className="mt-5 rounded-control border border-app-border bg-app-surface-sunken/40 p-3 text-metadata text-app-text-secondary">
                    {t('auth.open_window_prompt')}
                </div>
              </div>
            </div>
        )
    }

    const [step, setStep] = useState<AuthStep>("setup");
    const [loading, setLoading] = useState(false);

    const [apiId, setApiId] = useState("");
    const [apiHash, setApiHash] = useState("");

    const [phone, setPhone] = useState("");
    const [code, setCode] = useState("");
    const [password, setPassword] = useState("");
    const [error, setError] = useState<string | null>(null);
    const [floodWait, setFloodWait] = useState<number | null>(null);
    const [showHelp, setShowHelp] = useState(false);
    const [showRecovery, setShowRecovery] = useState(false);
    const [showDonate, setShowDonate] = useState(false);
    const isMobile = typeof navigator !== 'undefined' && /android|iphone|ipad|ipod/i.test(navigator.userAgent.toLowerCase());
    const [loginMethod, setLoginMethod] = useState<'phone' | 'qr'>(() => isMobile ? 'phone' : 'qr');
    const [codeDelivery, setCodeDelivery] = useState<CodeRequestResult | null>(null);
    const [resendWait, setResendWait] = useState(0);

    useEffect(() => {
        if (isMobile && loginMethod !== 'phone') {
            setLoginMethod('phone');
        }
    }, [isMobile, loginMethod]);
    const [qrUrl, setQrUrl] = useState<string | null>(null);
    const [qrPolling, setQrPolling] = useState(false);
    const [passwordHint, setPasswordHint] = useState<string | null>(null);
    const qrRun = useRef<{ timer?: number } | null>(null);

    useEffect(() => () => {
        window.clearTimeout(qrRun.current?.timer);
        qrRun.current = null;
    }, []);

    const stopQr = () => {
        window.clearTimeout(qrRun.current?.timer);
        qrRun.current = null;
        setQrPolling(false);
        setQrUrl(null);
    };

    const leaveQr = () => {
        if (loginMethod !== 'qr') return;
        stopQr();
        setPasswordHint(null);
        setLoading(false);
        void invoke('cmd_auth_cancel_code').catch(() => {});
    };


    useEffect(() => {
        if (!floodWait) return;
        const interval = setInterval(() => {
            setFloodWait(prev => {
                if (prev === null || prev <= 1) return null;
                return prev - 1;
            });
        }, 1000);
        return () => clearInterval(interval);
    }, [floodWait]);

    useEffect(() => {
        if (resendWait <= 0) return;
        const interval = setInterval(() => {
            setResendWait((previous) => Math.max(0, previous - 1));
        }, 1000);
        return () => clearInterval(interval);
    }, [resendWait]);

    useEffect(() => {
        if (!usesLegacyStore(profiles)) return;
        const initStore = async () => {
            try {
                const store = await load('config.json');
                const savedId = await store.get<string>('api_id');
                const legacyHash = await store.get<string>('api_hash');
                let savedHash: string | null = null;
                let secureLoadFailed = false;
                try {
                    savedHash = await invoke<string | null>('cmd_load_api_hash');
                } catch {
                    // A legacy value can still be used for this launch without
                    // deleting it. New values are never written back as JSON.
                    savedHash = legacyHash ?? null;
                    secureLoadFailed = true;
                }

                if ((!savedHash || secureLoadFailed) && legacyHash) {
                    // Delete the legacy plaintext copy only after the platform
                    // credential manager confirms the migration succeeded.
                    try {
                        await invoke('cmd_store_api_hash', { apiHash: legacyHash });
                        savedHash = legacyHash;
                        try {
                            await store.delete('api_hash');
                            await store.save();
                        } catch {
                            // Secure storage already succeeded. Keep using it and
                            // retry legacy cleanup on the next launch.
                        }
                    } catch {
                        // Keep the legacy value for this launch and retry secure
                        // migration next time; never delete the only working copy.
                        savedHash = legacyHash;
                    }
                }

                if (savedId && savedHash) {
                    setApiId(savedId);
                    setApiHash(savedHash);
                }
            } catch {
                // config not found, starting fresh
            }
        };
        initStore();
    }, []);

    const saveCredentials = async () => {
        await invoke('cmd_store_api_hash', { apiHash });
        if (!usesLegacyStore(profiles)) return;
        const store = await load('config.json');
        await store.set('api_id', apiId);
        await store.delete('api_hash');
        await store.save();
    };

    const handleSetupSubmit = async (e: React.FormEvent) => {
        e.preventDefault();

        if (apiId.includes(' ') || apiHash.includes(' ')) {
            setError(t('auth_copy.no_spaces'));
            return;
        }

        if (!apiId || !apiHash) {
            setError(t('auth_copy.credentials_required'));
            return;
        }
        setError(null);
        try {
            await saveCredentials();
        } catch {
            setError(t('common.operation_failed'));
            return;
        }
        setStep("phone");
        setLoginMethod(isMobile ? 'phone' : 'qr');
        setQrUrl(null);
        setQrPolling(false);
        if (!isMobile) void handleQrLogin();
    };

    const handleQrLogin = async () => {
        stopQr();
        setPasswordHint(null);
        setError(null);
        const id = parseInt(apiId, 10);
        if (Number.isNaN(id)) { setError(t('auth_copy.id_number')); return; }
        const run: { timer?: number } = {};
        qrRun.current = run;

        // Schedule the next poll only after this request returns. A newer
        // attempt, method change or unmount invalidates outstanding replies.
        const request = async (poll: boolean, attempt?: number): Promise<void> => {
            if (qrRun.current !== run) return;
            if (!poll) setLoading(true);
            try {
                const command = poll ? 'cmd_auth_qr_poll' : 'cmd_auth_qr_login';
                const reply = await invoke<QrReply>(command, { apiId: id, apiHash, attempt });
                if (qrRun.current !== run) return;
                setLoading(false);
                const result = qrResult(reply);
                switch (result.status) {
                    case 'pending':
                        if (result.url) setQrUrl(result.url);
                        setQrPolling(true);
                        run.timer = window.setTimeout(() => void request(true, result.attempt ?? attempt), 3000);
                        break;
                    case 'expired':
                        setQrUrl(null);
                        setQrPolling(false);
                        if (poll) await request(false);
                        else setError(t('action_errors.expired'));
                        break;
                    case 'authorized':
                        stopQr();
                        onLogin();
                        break;
                    case 'password_required':
                        stopQr();
                        setPassword("");
                        setPasswordHint(result.hint ?? null);
                        setStep("password");
                        break;
                }
            } catch (err: unknown) {
                if (qrRun.current !== run) return;
                stopQr();
                setLoading(false);
                handleAuthError(err);
            }
        };
        await request(false);
    };

    const applyCodeRequestResult = (codeRequest: CodeRequestResult) => {
        if (codeRequest.status === "authorized") {
            onLogin();
            return;
        }

        setCode("");
        setCodeDelivery(codeRequest);
        setResendWait(Math.max(0, codeRequest.resendAfterSeconds ?? 0));
        setStep("code");
    };

    const handleAuthError = (err: unknown) => {
        const message = err instanceof Error ? err.message : String(err);
        const floodMatch = message.match(/FLOOD_WAIT_(\d+)/);
        if (floodMatch) {
            setFloodWait(Number.parseInt(floodMatch[1], 10));
            return;
        }
        const wait = message.match(/^The code can be resent in (\d+) seconds\.$/);
        if (wait) {
            setResendWait(Number(wait[1]));
            return;
        }
        const key = signInErrorKey(message);
        if (key === 'action_errors.expired' && /No (?:active phone login|password session found)/i.test(message)) {
            setCode('');
            setPassword('');
            setPasswordHint(null);
            setCodeDelivery(null);
            setResendWait(0);
            setQrPolling(false);
            setQrUrl(null);
            setLoginMethod('phone');
            setStep('phone');
        }
        setError(t(key));
    };

    const handlePhoneSubmit = async (e: React.FormEvent) => {
        e.preventDefault();
        setLoading(true);
        setError(null);
        try {
            const idInt = parseInt(apiId, 10);
            if (Number.isNaN(idInt)) { setError(t('auth_copy.id_number')); return; }

            const codeRequest = await invoke<CodeRequestResult>("cmd_auth_request_code", {
                phone,
                apiId: idInt,
                apiHash: apiHash
            });
            applyCodeRequestResult(codeRequest);
        } catch (err: unknown) {
            handleAuthError(err);
        } finally {
            setLoading(false);
        }
    };

    const handleCodeSubmit = async (e: React.FormEvent) => {
        e.preventDefault();
        setLoading(true);
        setError(null);
        try {
            const signInResult = await invoke<{ success: boolean; next_step?: string }>("cmd_auth_sign_in", { code });
            if (signInResult.success) {
                onLogin();
            } else if (signInResult.next_step === "password") {
                setStep("password");
            } else {
                setError(t('common.operation_failed'));
            }
        } catch (err: unknown) {
            handleAuthError(err);
        } finally {
            setLoading(false);
        }
    };

    const handlePasswordSubmit = async (e: React.FormEvent) => {
        e.preventDefault();
        setLoading(true);
        setError(null);
        setPassword("");
        try {
            const passwordResult = await invoke<{ success: boolean; next_step?: string }>("cmd_auth_check_password", { password });
            if (passwordResult.success) {
                onLogin();
            } else {
                setError(t('common.operation_failed'));
            }
        } catch (err: unknown) {
            handleAuthError(err);
        } finally {
            setLoading(false);
        }
    };

    const handleResendCode = async () => {
        if (resendWait > 0 || loading) return;
        setLoading(true);
        setError(null);
        try {
            const codeRequest = await invoke<CodeRequestResult>("cmd_auth_resend_code");
            applyCodeRequestResult(codeRequest);
        } catch (err: unknown) {
            handleAuthError(err);
        } finally {
            setLoading(false);
        }
    };

    const handleChangePhone = async () => {
        stopQr();
        setPasswordHint(null);
        setLoginMethod("phone");
        try {
            await invoke("cmd_auth_cancel_code");
        } catch {
            // Cancellation is best-effort; local backend state is always cleared.
        }
        setCode("");
        setCodeDelivery(null);
        setResendWait(0);
        setError(null);
        setStep("phone");
    };

    const handleUseQrInstead = () => {
        setCode("");
        setCodeDelivery(null);
        setResendWait(0);
        setError(null);
        setStep("phone");
        setLoginMethod("qr");
        setQrUrl(null);
        setQrPolling(false);
        void handleQrLogin();
    };

    const handleOpenFragment = async () => {
        if (!codeDelivery?.fragmentUrl) return;
        try {
            const target = new URL(codeDelivery.fragmentUrl);
            const isFragment = target.protocol === "https:"
                && (target.hostname === "fragment.com" || target.hostname.endsWith(".fragment.com"));
            if (!isFragment) throw new Error(t('auth.fragment_url_invalid'));
            await open(target.toString());
        } catch {
            setError(t("auth.fragment_url_invalid"));
        }
    };

    const deliveryMessage = (() => {
        if (!codeDelivery) return "";
        const hint = codeDelivery.destinationHint ?? "";
        switch (codeDelivery.delivery) {
            case "telegram_app": return t("auth.code_sent_telegram_app");
            case "sms": return t("auth.code_sent_sms");
            case "call": return t("auth.code_sent_call");
            case "flash_call": return t("auth.code_sent_flash_call", { hint });
            case "missed_call": return t("auth.code_sent_missed_call", { hint });
            case "email": return t("auth.code_sent_email", { hint });
            case "fragment": return t("auth.code_sent_fragment");
            case "sms_word": return t("auth.code_sent_sms_word", { hint });
            case "sms_phrase": return t("auth.code_sent_sms_phrase", { hint });
            case "email_setup":
            case "firebase":
            default: return t("auth.code_delivery_unsupported");
        }
    })();

    return (
        <div className="auth-gradient relative flex h-full w-full items-center justify-center overflow-y-auto p-4 pt-[calc(1rem+env(safe-area-inset-top,24px))] text-app-text sm:p-6">
            <AuthThemeToggle />
            {!!profiles?.profiles.length && (
              <div className="absolute start-4 top-4 z-10 max-w-[65%]">
                <Suspense fallback={null}><AccountTrigger onLogout={signOut} /></Suspense>
              </div>
            )}

            <motion.div
                data-ui-motion
                initial={reducedMotion ? false : { opacity: 0, y: 8 }}
                animate={{ opacity: 1, y: 0 }}
                transition={transition(160)}
                className="auth-glass my-auto w-full max-w-[26rem] rounded-overlay p-5 sm:p-6"
            >
                <div className="mb-6 text-center">
                    <div className="mx-auto mb-3 flex h-11 w-11 items-center justify-center">
                        <img src="/logo.svg" alt={i18n.t('common.app_title')} className="w-full h-full" />
                    </div>
                    <h1 className="text-app-title font-semibold tracking-[-0.01em] text-app-text">{i18n.t("common.app_title")}</h1>
                    <p className="mt-1 text-metadata text-app-text-secondary">{i18n.t("auth.tagline")}</p>
                </div>

                <>
                    {floodWait ? (
                        <motion.div
                            key="flood"
                            data-ui-motion
                            initial={reducedMotion ? false : { opacity: 0 }}
                            transition={transition(120)}
                            animate={{ opacity: 1 }}
                            className="space-y-5 text-center"
                        >
                            <div className="mx-auto flex h-12 w-12 items-center justify-center rounded-container bg-app-danger/10">
                                <span className="text-xl">⏳</span>
                            </div>
                            <div>
                                <h2 className="text-app-title font-semibold text-app-text">{i18n.t("auth.too_many_requests")}</h2>
                                <p className="mt-2 text-ui text-app-text-secondary">{i18n.t("auth.flood_wait_msg")}</p>
                                <p className="text-ui text-app-text-secondary">{i18n.t("auth.please_wait")}</p>
                            </div>

                            <div className="flex items-center justify-center font-mono text-3xl font-semibold tabular-nums text-app-accent">
                                {Math.floor(floodWait / 60)}:{(floodWait % 60).toString().padStart(2, '0')}
                            </div>

                            <p className="mt-4 text-metadata text-app-danger">
                                {i18n.t("auth.timer_reset_warning")}
                            </p>
                        </motion.div>
                    ) : (
                        <>
                            {step === "setup" && (
                                <AuthSetupStep
                                    apiId={apiId}
                                    apiHash={apiHash}
                                    isMobile={isMobile}
                                    onApiIdChange={setApiId}
                                    onApiHashChange={setApiHash}
                                    onSubmit={handleSetupSubmit}
                                    onShowHelp={() => setShowHelp(true)}
                                    onDevLogin={onLogin}
                                />
                            )}
                            {step === "phone" && (
                                <AuthMethodStep
                                    isMobile={isMobile}
                                    loginMethod={loginMethod}
                                    loading={loading}
                                    phone={phone}
                                    qrUrl={qrUrl}
                                    qrPolling={qrPolling}
                                    onPhoneChange={setPhone}
                                    onSelectPhone={() => { leaveQr(); setLoginMethod("phone"); setError(null); }}
                                    onSelectQr={() => {
                                        // Only an explicit refresh should replace a live or pending code.
                                        if (loginMethod === 'qr' && qrRun.current) return;
                                        setLoginMethod("qr");
                                        void handleQrLogin();
                                    }}
                                    onPhoneSubmit={handlePhoneSubmit}
                                    onQrLogin={() => { void handleQrLogin(); }}
                                    onBack={() => { leaveQr(); setStep("setup"); }}
                                />
                            )}
                            {step === "code" && (
                                <AuthCodeStep
                                    codeDelivery={codeDelivery}
                                    deliveryMessage={deliveryMessage}
                                    code={code}
                                    loading={loading}
                                    resendWait={resendWait}
                                    isMobile={isMobile}
                                    onCodeChange={setCode}
                                    onSubmit={handleCodeSubmit}
                                    onOpenFragment={() => { void handleOpenFragment(); }}
                                    onResend={() => { void handleResendCode(); }}
                                    onUseQr={handleUseQrInstead}
                                    onChangePhone={() => { void handleChangePhone(); }}
                                />
                            )}
                            {step === "password" && (
                                <AuthPasswordStep
                                    password={password}
                                    hint={passwordHint}
                                    loading={loading}
                                    onPasswordChange={setPassword}
                                    onSubmit={handlePasswordSubmit}
                                    onBack={() => {
                                        // The login code was consumed when Telegram asked for the
                                        // password, so going back restarts from the sign-in method.
                                        setPassword("");
                                        void handleChangePhone();
                                    }}
                                />
                            )}
                        </>
                    )}
                </>

                {error && (
                    <motion.div
                        data-ui-motion
                        initial={reducedMotion ? false : { opacity: 0, y: 10 }}
                        transition={transition(120)}
                        animate={{ opacity: 1, y: 0 }}
                        className="mt-5 flex items-start gap-2 rounded-control border border-app-danger/20 bg-app-danger/10 p-3"
                    >
                        <div className="w-1.5 h-1.5 rounded-full bg-red-500 mt-2 shrink-0" />
                        <p className="text-ui leading-snug text-app-danger">{error}</p>
                    </motion.div>
                )}

                <div className="mt-6 border-t border-app-border-subtle pt-3 text-center">
                    <button type="button" className="quiet-control auth-secondary-action mx-auto px-2" onClick={() => setShowRecovery(true)}>{t('common.offline_files')}</button>
                    {showRecovery && <Suspense fallback={null}><OfflineFileRecovery onClose={() => setShowRecovery(false)} /></Suspense>}
                    <button
                        onClick={() => setShowDonate(true)}
                        className="quiet-control auth-secondary-action mx-auto px-2"
                    >
                        <Heart className="w-3.5 h-3.5 text-red-500/80" />
                        {i18n.t("auth.donate")}
                    </button>
                </div>
            </motion.div>


            <>
                {showHelp && (
                    <motion.div
                        data-ui-motion
                        initial={reducedMotion ? false : { opacity: 0 }}
                        transition={transition(120)}
                        animate={{ opacity: 1 }}
                        className="fixed inset-0 z-50 flex items-center justify-center bg-app-overlay p-4 backdrop-blur-sm"
                        onClick={() => setShowHelp(false)}
                    >
                        <motion.div
                            data-ui-motion
                            initial={reducedMotion ? false : { scale: 0.95, opacity: 0 }}
                            transition={transition(160)}
                            animate={{ scale: 1, opacity: 1 }}
                            className="quiet-raised max-h-[80vh] w-full max-w-lg overflow-y-auto p-5 sm:p-6"
                            onClick={(e) => e.stopPropagation()}
                        >
                            <div className="mb-5 flex items-center justify-between">
                                <h2 className="text-app-title font-semibold text-app-text">{i18n.t("auth.getting_started")}</h2>
                                <button onClick={() => setShowHelp(false)} className="quiet-control flex h-8 w-8 items-center justify-center text-app-text-secondary hover:text-app-text" aria-label={i18n.t("auth.close_help")}>
                                    <X className="h-4 w-4" />
                                </button>
                            </div>

                            <div className="space-y-5 text-app-text">
                                <div className="rounded-control border border-app-accent/20 bg-app-selected p-3">
                                    <p className="text-ui leading-relaxed text-app-text-secondary">
                                        {t('auth_copy.help_intro')}
                                    </p>
                                </div>

                                <div className="space-y-2">
                                    <h3 className="flex items-center gap-2 text-ui font-semibold">
                                        <span className="flex h-5 w-5 items-center justify-center rounded-full bg-app-accent text-badge font-semibold text-app-accent-contrast">1</span>
                                        {t('auth_copy.portal_heading')}
                                    </h3>
                                    <p className="ms-7 text-ui leading-relaxed text-app-text-secondary">
                                        <Trans i18nKey="auth_copy.portal_instruction" components={{ portal: <button type="button" onClick={(e) => { e.preventDefault(); open('https://my.telegram.org'); }} className="cursor-pointer text-app-accent underline hover:text-app-text" /> }} />
                                    </p>
                                </div>

                                <div className="space-y-2">
                                    <h3 className="flex items-center gap-2 text-ui font-semibold">
                                        <span className="flex h-5 w-5 items-center justify-center rounded-full bg-app-accent text-badge font-semibold text-app-accent-contrast">2</span>
                                        {t('auth_copy.create_heading')}
                                    </h3>
                                    <p className="ms-7 text-ui leading-relaxed text-app-text-secondary">
                                        {t('auth_copy.create_instruction')}
                                    </p>
                                </div>

                                <div className="space-y-2">
                                    <h3 className="flex items-center gap-2 text-ui font-semibold">
                                        <span className="flex h-5 w-5 items-center justify-center rounded-full bg-app-accent text-badge font-semibold text-app-accent-contrast">3</span>
                                        {t('auth_copy.copy_heading')}
                                    </h3>
                                    <p className="ms-7 text-ui leading-relaxed text-app-text-secondary">
                                        {t('auth_copy.copy_instruction', { apiId: t('auth.api_id'), apiHash: t('auth.api_hash') })}
                                    </p>
                                </div>

                                <div className="rounded-control border border-app-border bg-app-surface-sunken/35 p-3">
                                    <p className="text-metadata leading-relaxed text-app-text-secondary">
                                        <button type="button" className="font-semibold text-app-accent underline" aria-label={t('settings.tab_privacy')}
                                            onClick={() => void open('https://github.com/caamer20/Telegram-Drive/blob/main/PRIVACY.md').catch(() => toast.error(t('common.operation_failed')))}>
                                            {t('auth_copy.privacy')}
                                        </button>{' '}{t('auth.privacy_note')}
                                    </p>
                                </div>

                                <button
                                    type="button"
                                    onClick={(e) => { e.preventDefault(); open('https://my.telegram.org'); }}
                                    className="quiet-control auth-primary-action"
                                >
                                    <ExternalLink className="w-4 h-4" />
                                    {t('auth_copy.open_portal')}
                                </button>
                            </div>
                        </motion.div>
                    </motion.div>
                )}
            </>

            <>
                {showDonate && (
                    <motion.div
                        data-ui-motion
                        initial={reducedMotion ? false : { opacity: 0 }}
                        transition={transition(120)}
                        animate={{ opacity: 1 }}
                        className="fixed inset-0 z-50 flex items-center justify-center bg-app-overlay p-4 backdrop-blur-sm"
                        onClick={() => setShowDonate(false)}
                    >
                        <motion.div
                            data-ui-motion
                            initial={reducedMotion ? false : { scale: 0.95, opacity: 0 }}
                            transition={transition(160)}
                            animate={{ scale: 1, opacity: 1 }}
                            className="quiet-raised w-full max-w-sm p-5"
                            onClick={(e) => e.stopPropagation()}
                        >
                            <div className="relative mb-5 flex items-center justify-center">
                                <h2 className="text-center text-app-title font-semibold text-app-text">
                                    {t('supporter_license.auth_title')}
                                </h2>
                                <button onClick={() => setShowDonate(false)} className="quiet-control absolute end-0 flex h-8 w-8 items-center justify-center text-app-text-secondary hover:text-app-text" aria-label={t('supporter_license.auth_close')}>
                                    <X className="h-4 w-4" />
                                </button>
                            </div>

                            <div className="space-y-4 text-center">
                                <p className="mb-5 text-ui leading-relaxed text-app-text-secondary">
                                    {t('supporter_license.auth_description')}
                                </p>

                                <div className="space-y-4">
                                    <a href="#" onClick={(e) => { e.preventDefault(); open('https://link.trustwallet.com/send?address=ltc1q6wkr5ac4u0pxx4hx7xgwn0gsaku25ws0df73rp&asset=c2'); }} className="block hover:opacity-80 transition-opacity">
                                        <img src="/donation/ltc.svg" alt={t('supporter_license.donate_ltc')} className="mx-auto h-[28px]" />
                                    </a>

                                    <a href="#" onClick={(e) => { e.preventDefault(); open('https://link.trustwallet.com/send?asset=c0&address=bc1q5pt7m2fk6w0dzsnf6vvd5k6nw5k44785286ujy'); }} className="block hover:opacity-80 transition-opacity">
                                        <img src="/donation/btc.svg" alt={t('supporter_license.donate_btc')} className="mx-auto h-[28px]" />
                                    </a>
                                    <p className="text-metadata leading-5 text-app-text-tertiary">{t('supporter_license.auth_crypto_note')}</p>
                                </div>
                            </div>
                        </motion.div>
                    </motion.div>
                )}
            </>

        </div>
    );
}
