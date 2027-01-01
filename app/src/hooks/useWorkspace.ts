import { useCallback, useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { listen } from '@tauri-apps/api/event';
import { getCurrentAccountId } from '../services/currentAccount';
import { indexWorkspace, mutateWorkspace, readWorkspace, type WorkspaceMutation } from '../services/workspace';

export function useWorkspace(suspended = false) {
    const queryClient = useQueryClient();
    const [ownerId, setOwnerId] = useState<string | null>(null);
    const [accountError, setAccountError] = useState<string | null>(null);
    const [indexing, setIndexing] = useState(false);
    const [accessRevision, setAccessRevision] = useState(0);
    const currentOwner = useRef(ownerId); currentOwner.current = ownerId;
    const lookupGeneration = useRef(0);
    const mutationGeneration = useRef(0);
    const indexGeneration = useRef(0);
    const session = useRef(0);
    const retire = useCallback(() => {
        const previous = currentOwner.current;
        session.current++;
        lookupGeneration.current++;
        mutationGeneration.current++;
        indexGeneration.current++;
        setIndexing(false);
        setAccessRevision(value => value + 1);
        currentOwner.current = null;
        setOwnerId(null);
        if (previous) queryClient.removeQueries({ queryKey: ['workspace', previous], exact: true });
    }, [queryClient]);
    const refreshAccount = useCallback(async () => {
        const request = ++lookupGeneration.current;
        try {
            const id = await getCurrentAccountId();
            if (request !== lookupGeneration.current) return;
            if (currentOwner.current && currentOwner.current !== id) retire();
            currentOwner.current = id;
            setOwnerId(id); setAccountError(null);
        } catch (error) {
            if (request !== lookupGeneration.current) return;
            retire(); setAccountError(String(error));
        }
    }, [retire]);
    useEffect(() => {
        let active = true;
        const check = () => { void refreshAccount(); };
        const changed = () => {
            if (!active) return;
            retire();
            check();
        };
        const subscriptions = ['vault-locked', 'vault-unlocked', 'account-switched']
            .map(event => listen(event, changed));
        check(); document.addEventListener('visibilitychange', check);
        return () => {
            active = false;
            session.current++;
            lookupGeneration.current++;
            mutationGeneration.current++;
            indexGeneration.current++;
            document.removeEventListener('visibilitychange', check);
            subscriptions.forEach(value => void value.then(unlisten => unlisten()).catch(() => undefined));
        };
    }, [refreshAccount, retire]);
    // A closed library must not retain readable workspace snapshots across a vault change.
    const query = useQuery({ queryKey: ['workspace', ownerId], queryFn: ({ signal }) => readWorkspace(ownerId!, () => !signal.aborted && currentOwner.current === ownerId),
        networkMode: 'always', enabled: !!ownerId && !suspended, gcTime: 0, refetchInterval: indexing && !suspended ? 1000 : false });
    const accountFailure = useCallback((error: unknown, requestOwner: string) => {
        if (currentOwner.current === requestOwner && String(error).includes('ACCOUNT_')) {
            retire(); setAccountError(String(error));
        }
    }, [retire]);
    useEffect(() => { if (ownerId && query.error) accountFailure(query.error, ownerId); }, [ownerId, query.error, accountFailure]);
    const mutate = useCallback(async (mutation: WorkspaceMutation) => {
        if (!ownerId || currentOwner.current !== ownerId) throw new Error('ACCOUNT_REQUIRED');
        const access = session.current;
        const current = () => session.current === access && currentOwner.current === ownerId;
        const generation = ++mutationGeneration.current;
        // A read started before this write must not overwrite its newer result.
        await queryClient.cancelQueries({ queryKey: ['workspace', ownerId], exact: true });
        try {
            const next = await mutateWorkspace(ownerId, mutation, current);
            if (currentOwner.current === ownerId && generation === mutationGeneration.current) queryClient.setQueryData(['workspace', ownerId], next);
        } catch (error) { if (current()) accountFailure(error, ownerId); throw error; }
        finally {
            if (currentOwner.current === ownerId && generation === mutationGeneration.current) void queryClient.invalidateQueries({ queryKey: ['workspace', ownerId], exact: true });
        }
    }, [ownerId, queryClient, accountFailure]);
    const index = useCallback(async (folderIds: (number | null)[]) => {
        if (!ownerId || currentOwner.current !== ownerId) throw new Error('ACCOUNT_REQUIRED');
        const access = session.current;
        const current = () => session.current === access && currentOwner.current === ownerId;
        const request = ++indexGeneration.current;
        const generation = mutationGeneration.current;
        setIndexing(true);
        try {
            const next = await indexWorkspace(ownerId, folderIds, current);
            if (currentOwner.current === ownerId && request === indexGeneration.current && generation === mutationGeneration.current) queryClient.setQueryData(['workspace', ownerId], next);
        } catch (error) { if (current()) accountFailure(error, ownerId); throw error; }
        finally {
            if (request === indexGeneration.current) setIndexing(false);
            if (request === indexGeneration.current && currentOwner.current === ownerId) void queryClient.invalidateQueries({ queryKey: ['workspace', ownerId], exact: true });
        }
    }, [ownerId, queryClient, accountFailure]);
    return { ...query, ownerId, accountError, indexing, mutate, index, refreshAccount, accessRevision };
}
