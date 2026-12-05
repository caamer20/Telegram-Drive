import { useState, useEffect, useCallback, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { DetailedCacheInfo, OfflineCacheStatus, TranscodeCapabilities } from '../../../../../types';
import { getDetailedTranscodeCache, transcodeCacheErrorMessage } from '../../../../../services/transcodeCacheClient';
import { useActionScope } from '../../../../../hooks/useActionScope';
import { useSettingsSession } from './SettingsSession';

export function useCacheSettingsTab() {
    const { active } = useSettingsSession();
    const capture = useActionScope(active ? 'cache' : null);
    const [clearing, setClearing] = useState(false);

    // Transcode cache state
    const [transcodeCache, setTranscodeCache] = useState<DetailedCacheInfo | null>(null);
    const [cacheLoading, setCacheLoading] = useState(false);
    const [cacheError, setCacheError] = useState<string | null>(null);
    const [transcodeCapabilities, setTranscodeCapabilities] = useState<TranscodeCapabilities | null>(null);
    const cacheRequestId = useRef(0);
    const [offlineCache, setOfflineCache] = useState<OfflineCacheStatus | null>(null);
    const [offlineCacheLoading, setOfflineCacheLoading] = useState(false);
    const [offlineCacheError, setOfflineCacheError] = useState<string | null>(null);
    const [clearingVariant, setClearingVariant] = useState<string | null>(null); // file_key:quality being cleared

    // Fetch transcode cache info
    const fetchTranscodeCache = useCallback(async (refresh = false) => {
        const current = capture();
        if (!current()) return;
        const requestId = ++cacheRequestId.current;
        setCacheLoading(true);
        setCacheError(null);
        try {
            const cacheDetails = await getDetailedTranscodeCache(refresh);
            if (current() && cacheRequestId.current === requestId) {
                setTranscodeCache(cacheDetails);
                setCacheError(cacheDetails.last_error && cacheDetails.entries.length === 0
                    ? cacheDetails.last_error
                    : null);
            }
        } catch (error) {
            if (current() && cacheRequestId.current === requestId) {
                setTranscodeCache(null);
                setCacheError(transcodeCacheErrorMessage(error));
            }
        } finally {
            if (current() && cacheRequestId.current === requestId) {
                setCacheLoading(false);
            }
        }
    }, [capture]);

    const fetchTranscodeCapabilities = useCallback(async () => {
        const current = capture();
        if (!current()) return;
        try {
            const capabilities = await invoke<TranscodeCapabilities>('cmd_get_transcode_capabilities');
            if (current()) setTranscodeCapabilities(capabilities);
        } catch {
            if (current()) setTranscodeCapabilities(null);
        }
    }, [capture]);

    const fetchOfflineCache = useCallback(async () => {
        const current = capture();
        if (!current()) return;
        setOfflineCacheLoading(true);
        setOfflineCacheError(null);
        try {
            const cacheStatus = await invoke<OfflineCacheStatus>('cmd_get_offline_cache_status');
            if (current()) setOfflineCache(cacheStatus);
        } catch (error) {
            if (!current()) return;
            setOfflineCache(null);
            setOfflineCacheError(error instanceof Error ? error.message : String(error));
        } finally {
            if (current()) setOfflineCacheLoading(false);
        }
    }, [capture]);

    // Load transcode cache when on general tab
    useEffect(() => {
        if (active) {
            fetchTranscodeCache();
            fetchTranscodeCapabilities();
            fetchOfflineCache();
        }
    }, [active, fetchOfflineCache, fetchTranscodeCache, fetchTranscodeCapabilities]);

    useEffect(() => {
        if (!active || !transcodeCache?.scan_in_progress) return;
        const interval = window.setInterval(() => void fetchTranscodeCache(false), 1_000);
        return () => window.clearInterval(interval);
    }, [active, fetchTranscodeCache, transcodeCache?.scan_in_progress]);

    return {
        capture, clearing, setClearing, transcodeCache, cacheLoading, cacheError,
        transcodeCapabilities, offlineCache, offlineCacheLoading, setOfflineCacheLoading,
        offlineCacheError, clearingVariant, setClearingVariant, fetchTranscodeCache,
        fetchOfflineCache
    };
}
