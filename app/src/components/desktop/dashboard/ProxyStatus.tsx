import { createContext, useCallback, useContext, useLayoutEffect, useState, type ReactNode } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useSettings } from '../../../context/SettingsContext';

interface ProxyStatus {
    reachable: boolean;
    latency_ms: number;
    applyFailed?: boolean;
}

const Status = createContext<ProxyStatus | null>(null);
const ProxyChange = createContext<(applying: Promise<unknown>) => void>(() => {});

export function useProxyChange() {
    return useContext(ProxyChange);
}

export function useProxyStatus() {
    return useContext(Status);
}

// Mounted under the account-keyed desktop tree. The toolbar and settings
// display the same result even when one of them opens during a slow check.
export function ProxyStatusProvider({ children }: { children: ReactNode }) {
    const { settings } = useSettings();
    const { proxyEnabled, proxyLiveStateEnabled } = settings;
    // Observe only whether the latest ordered native write succeeded. Neither
    // endpoint credentials nor the native error belong in the polling context.
    const [applied, setApplied] = useState<Promise<boolean>>();
    const trackChange = useCallback((applying: Promise<unknown>) => {
        setApplied(applying.then(() => true, () => false));
    }, []);
    const [status, setStatus] = useState<ProxyStatus | null>(null);

    useLayoutEffect(() => {
        setStatus(null);
        if (!proxyEnabled || !proxyLiveStateEnabled) return;
        let active = true;
        let issued = 0;
        let lastResponse = 0;
        let pending = 0;
        const check = async () => {
            // A multi-address check can outlast the interval. Bound overlap
            // without letting a slow previous result replace a newer one.
            if (pending >= 2) return;
            const request = ++issued;
            pending++;
            let result: ProxyStatus;
            try {
                result = await invoke<ProxyStatus>('cmd_get_proxy_status');
            } catch {
                result = { reachable: false, latency_ms: -1 };
            } finally {
                pending--;
            }
            if (active && request > lastResponse) {
                lastResponse = request;
                setStatus(result);
            }
        };
        let timer: number | undefined;
        const start = () => {
            if (!active) return;
            void check();
            timer = window.setInterval(check, 5000);
        };
        if (!applied) start();
        else void applied.then(ok => {
            if (ok) start();
            else if (active) setStatus({ reachable: false, latency_ms: -1, applyFailed: true });
        });
        return () => {
            active = false;
            window.clearInterval(timer);
        };
    }, [proxyEnabled, proxyLiveStateEnabled, applied]);

    return <ProxyChange.Provider value={trackChange}>
        <Status.Provider value={status}>{children}</Status.Provider>
    </ProxyChange.Provider>;
}
