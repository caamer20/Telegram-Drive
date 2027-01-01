import type { UnlistenFn } from '@tauri-apps/api/event';
import {
    listenToDesktopTransfers, listDesktopTransfers,
    type DesktopTransferJob, type TransferDirection,
} from './desktopTransferEngine';

interface QueueObserver {
    current: () => boolean;
    upsert: (job: DesktopTransferJob) => void;
    restore: (jobs: DesktopTransferJob[]) => void;
    remove: (id: string) => number | undefined;
    error: (error: unknown) => void;
}

interface Connection {
    observers: Set<QueueObserver>;
    stop?: UnlistenFn;
}

// Only share listener setup. Once the list starts, later mounts (including
// a return to the same account) must get a new snapshot and event history.
const connecting = new Map<string, Connection>();

async function connect(ownerId: string, connection: Connection) {
    const { observers } = connection;
    const removed = new Map<string, number>();
    let pending = true;
    try {
        const stop = await listenToDesktopTransfers(job => {
            if (job.ownerId !== ownerId || job.revision <= (removed.get(job.id) ?? -1)) return;
            for (const observer of observers) if (observer.current()) observer.upsert(job);
        }, id => {
            // Native removal has only an ID. While loading, remember its last
            // revision too so a duplicate event cannot revive the removed job.
            let revision = removed.get(id) ?? -1;
            for (const observer of observers) {
                if (observer.current()) revision = Math.max(revision, observer.remove(id) ?? -1);
            }
            if (pending) removed.set(id, revision);
        });
        if (!observers.size) return stop();
        connection.stop = stop;
        connecting.delete(ownerId);
        const jobs = await listDesktopTransfers();
        if (!observers.size) return;
        const snapshot = jobs.filter(job => job.ownerId === ownerId && !removed.has(job.id));
        for (const observer of observers) if (observer.current()) observer.restore(snapshot);
    } catch (error) {
        // One shared request should generate one visible error. A failed
        // startup list still leaves the live event subscription attached.
        for (const observer of observers) {
            if (!observer.current()) continue;
            observer.error(error);
            break;
        }
    } finally {
        pending = false;
        removed.clear();
        if (connecting.get(ownerId) === connection) connecting.delete(ownerId);
    }
}

interface QueueProjection<Item> {
    ownerId: string;
    direction: TransferDirection;
    current: () => boolean;
    revisions: Map<string, number>;
    statuses: Map<string, string>;
    project: (job: DesktopTransferJob) => Item;
    update: (updater: (queue: Item[]) => Item[]) => void;
    transition: (job: DesktopTransferJob) => void;
    error: (error: unknown) => void;
}

/** Both directions project the same native startup list. Only live status
 * changes may trigger completion notices, prompts or folder refreshes. */
export function observeDesktopQueue<Item extends { id: string }>(projection: QueueProjection<Item>): UnlistenFn {
    const { ownerId, direction, current, revisions, statuses, project, update } = projection;
    const record = (job: DesktopTransferJob) => {
        revisions.set(job.id, job.revision);
        statuses.set(job.id, job.status);
        return project(job);
    };
    const observer: QueueObserver = {
        current,
        error: projection.error,
        upsert(job) {
            if (job.direction !== direction || job.revision < (revisions.get(job.id) ?? 0)) return;
            const previous = statuses.get(job.id);
            const item = record(job);
            update(queue => {
                if (!current()) return queue;
                const index = queue.findIndex(row => row.id === item.id);
                if (index < 0) return [...queue, item];
                const next = queue.slice();
                next[index] = item;
                return next;
            });
            if (previous !== job.status) projection.transition(job);
        },
        restore(jobs) {
            const incoming = new Map<string, Item>();
            for (const job of jobs) {
                if (job.direction !== direction) continue;
                const known = revisions.get(job.id);
                if (known !== undefined && job.revision <= known) continue;
                incoming.set(job.id, record(job));
            }
            if (!incoming.size) return;
            update(queue => {
                if (!current()) return queue;
                const next = new Map(queue.map(item => [item.id, item]));
                for (const [id, item] of incoming) next.set(id, item);
                return [...next.values()];
            });
        },
        remove(id) {
            const revision = revisions.get(id);
            revisions.delete(id);
            statuses.delete(id);
            update(queue => current() ? queue.filter(item => item.id !== id) : queue);
            return revision;
        },
    };

    const connection: Connection = connecting.get(ownerId) ?? { observers: new Set<QueueObserver>() };
    connection.observers.add(observer);
    if (!connecting.has(ownerId)) {
        connecting.set(ownerId, connection);
        void connect(ownerId, connection);
    }
    return () => {
        connection.observers.delete(observer);
        if (connection.observers.size) return;
        if (connecting.get(ownerId) === connection) connecting.delete(ownerId);
        connection.stop?.();
    };
}
