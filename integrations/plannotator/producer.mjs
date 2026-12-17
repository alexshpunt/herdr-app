import { randomUUID } from 'node:crypto';
import { createReviewRegistry } from './reviews.mjs';

// Owns the reviews of one Pi session. The caller supplies owner-checked label
// writes and server inspection so that no second process writes this snapshot.
export function createReviewProducer({ session, enabled, publish, metadata, alive, report, registryFactory = createReviewRegistry }) {
    const registry = registryFactory({ publish, inspect: alive, report });
    async function open(event, isClosed = () => false, standalone = false) {
        if (!enabled) {
            if (standalone) return { kind: 'external' };
            if (isClosed()) return { kind: 'closed' };
            return { kind: 'external' };
        }
        const details = await metadata(event.url, standalone ? undefined : event.action);
        if (!details) {
            if (standalone) return { kind: 'external' };
            if (isClosed()) return { kind: 'closed' };
            return { kind: 'external' };
        }
        if (isClosed()) return { kind: 'closed' };
        const id = event.id ?? randomUUID();
        const review = {
            id, title: details.title, fileCount: details.fileCount, waitsFor: details.waitsFor,
            createdAt: new Date(event.openedAt ?? Date.now()).toISOString(), url: event.url, session,
            ...(event.generation && { generation: event.generation }),
        };
        try {
            if (!await registry.add(review, details)) return { kind: 'closed' };
            if (isClosed()) { await registry.remove(id); return { kind: 'closed' }; }
            return { kind: 'published', review: id };
        } catch (error) {
            report(error);
            if (isClosed()) return { kind: 'closed' };
            if (standalone) return { kind: 'external' };
            return { kind: 'external' };
        }
    }
    return {
        start: () => enabled ? registry.start() : Promise.resolve(),
        open,
        resolve: (generation, isCurrent) => enabled ? registry.resolve(generation, isCurrent) : Promise.resolve(undefined),
        current: (generation, review, isCurrent) => enabled && registry.current(generation, review, isCurrent),
        standalone: (url, isClosed) => open({ url }, isClosed, true),
        close: receipt => registry.remove(receipt.review),
        stop: () => enabled ? registry.stop() : Promise.resolve(),
    };
}
