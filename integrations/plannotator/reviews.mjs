// The label is a complete snapshot, not one independently-written label per review.
// Serialize mutations so concurrent opens and closes cannot overwrite one another.
export function createReviewRegistry({ publish, inspect, report = console.error, interval = 2000 }) {
    const reviews = new Map();
    let stopped = false, chain = Promise.resolve(), timer;
    const serialize = operation => {
        const result = chain.then(operation);
        chain = result.catch(error => { report(error); });
        return result;
    };
    const snapshot = () => [...reviews.values()].map(({ review }) => review);
    const flush = () => publish(snapshot());
    async function check() {
        let changed = false;
        for (const [id, entry] of [...reviews]) {
            let alive;
            try { alive = await inspect(entry.review.url, entry.identity); }
            catch { continue; } // A temporary inspection failure must not discard a live review.
            if (alive === false && reviews.get(id) === entry) { reviews.delete(id); changed = true; }
        }
        if (changed) await flush();
    }
    function schedule() {
        if (stopped || timer || !reviews.size) return;
        timer = setTimeout(() => {
            timer = undefined;
            void serialize(check).catch(() => {}).finally(schedule);
        }, interval);
        timer.unref();
    }
    return {
        start: () => serialize(flush), // Remove a stale label left by a previous process.
        add: (review, identity) => serialize(async () => {
            if (stopped) return false;
            reviews.set(review.id, { review, identity });
            try { await flush(); }
            catch (error) { reviews.delete(review.id); throw error; }
            schedule();
            return true;
        }),
        remove: id => serialize(async () => {
            if (reviews.delete(id)) await flush();
        }),
        stop: () => {
            stopped = true;
            clearTimeout(timer);
            return serialize(async () => { reviews.clear(); await flush(); });
        },
    };
}
