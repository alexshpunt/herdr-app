// The label is a complete snapshot, not one independently-written label per review.
// Serialize mutations so concurrent opens and closes cannot overwrite one another.
export function createReviewRegistry({ publish, inspect, report = console.error, interval = 2000 }) {
    const reviews = new Map();
    let stopped = false, dirty = false, deferred = false, chain = Promise.resolve(), timer;
    const serialize = operation => {
        const result = chain.then(operation);
        chain = result.catch(error => { report(error); });
        return result;
    };
    const snapshot = () => [...reviews.values()].map(({ review }) => review);
    const flush = async () => {
        dirty = true;
        deferred = false;
        if (await publish(snapshot()) === false) deferred = true;
        else dirty = false;
    };
    async function check() {
        let changed = false;
        for (const [id, entry] of [...reviews]) {
            let alive;
            try { alive = await inspect(entry.review.url, entry.identity); }
            catch { continue; } // A temporary inspection failure must not discard a live review.
            if (alive === false && reviews.get(id) === entry) { reviews.delete(id); changed = true; }
        }
        if (changed || dirty) await flush();
    }
    function schedule() {
        if (stopped || timer || (!reviews.size && !dirty)) return;
        timer = setTimeout(() => {
            timer = undefined;
            void serialize(check).catch(() => {}).finally(schedule);
        }, deferred ? Math.min(interval, 250) : interval);
        timer.unref();
    }
    return {
        current: (generation, review, isCurrent) => {
            const matches = [...reviews.values()].filter(entry => entry.review.generation === generation);
            return !stopped && matches.length === 1 && matches[0].review === review && isCurrent(review);
        },
        // Attribution is not authority: the caller also verifies the pending
        // opening synchronously before and after the network identity probe.
        resolve: async (generation, isCurrent) => {
            const matches = () => [...reviews.values()].filter(entry => entry.review.generation === generation);
            const found = matches();
            if (stopped || typeof generation !== 'string' || found.length !== 1 || !isCurrent(found[0].review)) return;
            const entry = found[0];
            let alive;
            try { alive = await inspect(entry.review.url, entry.identity); } catch { return; }
            const after = matches();
            if (alive !== true || stopped || after.length !== 1 || after[0] !== entry || !isCurrent(entry.review)) return;
            return entry.review;
        },
        start: () => serialize(async () => {
            try { await flush(); } finally { schedule(); }
        }), // Remove a stale label left by a previous process.
        add: (review, identity) => serialize(async () => {
            if (stopped) return false;
            reviews.set(review.id, { review, identity });
            try { await flush(); }
            catch (error) { reviews.delete(review.id); schedule(); throw error; }
            schedule();
            return true;
        }),
        remove: id => serialize(async () => {
            if (reviews.delete(id)) {
                try { await flush(); } finally { schedule(); }
            }
        }),
        stop: () => {
            stopped = true;
            clearTimeout(timer);
            return serialize(async () => { reviews.clear(); await flush(); });
        },
    };
}
