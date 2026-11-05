use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use anyhow::{anyhow, Result};
use zolana_client::{HistoryFilters, Rpc};
use zolana_transaction::ShieldedTransaction;

use crate::err;

const INDEX_POLL: Duration = Duration::from_millis(500);

/// Indexer page size for the nullifier queries.
const PAGE_LIMIT: u32 = 100;

/// Polls `collect` until what it returns satisfies `ready` or `timeout`
/// passes. An indexer error does not end the poll: the next round retries
/// it, and a timeout reports the last error.
pub(crate) fn index_until<T>(
    timeout: Duration,
    what: &str,
    mut collect: impl FnMut() -> Result<Vec<T>>,
    ready: impl Fn(&[T]) -> bool,
) -> Result<Vec<T>> {
    let start = Instant::now();
    loop {
        let last_error = match collect() {
            Ok(found) if ready(&found) => return Ok(found),
            Ok(_) => None,
            Err(error) => Some(error),
        };
        if start.elapsed() >= timeout {
            return Err(match last_error {
                Some(error) => error.context(format!("timed out discovering {what}")),
                None => anyhow!("timed out discovering {what}"),
            });
        }
        std::thread::sleep(INDEX_POLL);
    }
}

/// Runs `scan` over every indexed transaction with an output or a message
/// tagged `tag`, page by page, and collects what it returns. A transaction
/// served on two pages is scanned once; it is keyed by signature and event
/// index, since one Solana transaction can emit several.
pub(crate) fn collect_tagged<I: Rpc, F: IntoIterator>(
    tag: [u8; 32],
    indexer: &I,
    mut scan: impl FnMut(&ShieldedTransaction) -> Result<F>,
) -> Result<Vec<F::Item>> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut token = None;
    loop {
        let page = indexer
            .get_shielded_transactions_by_tags(
                vec![tag],
                token,
                None,
                HistoryFilters::default(),
                None,
            )
            .map_err(err)?;
        for tx in page.data.iter().flat_map(|item| &item.events) {
            if seen.insert((tx.tx_signature, tx.event_index)) {
                found.extend(scan(tx)?);
            }
        }
        let Some(next) = page.continuation(token).map_err(err)? else {
            return Ok(found);
        };
        token = Some(next);
    }
}

/// The nullifiers among `nullifiers` that an indexed transaction spent.
pub(crate) fn spent_nullifiers<I: Rpc>(
    indexer: &I,
    nullifiers: &[[u8; 32]],
) -> Result<HashSet<[u8; 32]>> {
    let wanted: HashSet<_> = nullifiers.iter().copied().collect();
    let mut spent = HashSet::new();
    for chunk in nullifiers.chunks(PAGE_LIMIT as usize) {
        let mut token = None;
        loop {
            let page = indexer
                .get_shielded_transactions_by_nullifiers(
                    chunk.to_vec(),
                    token,
                    Some(PAGE_LIMIT),
                    HistoryFilters::default(),
                    None,
                )
                .map_err(err)?;
            spent.extend(
                page.data
                    .iter()
                    .flat_map(|item| &item.events)
                    .flat_map(|tx| tx.nullifiers.iter().copied())
                    .filter(|nullifier| wanted.contains(nullifier)),
            );
            let Some(next) = page.continuation(token).map_err(err)? else {
                break;
            };
            token = Some(next);
        }
    }
    Ok(spent)
}

#[cfg(test)]
mod tests {
    use anyhow::bail;

    use super::*;
    use crate::index::fixture::{deposit_fixture, FixtureIndexer};

    #[test]
    fn index_until_retries_errors_until_ready() {
        let mut rounds = 0;
        let found = index_until(
            Duration::from_secs(10),
            "numbers",
            || {
                rounds += 1;
                if rounds == 1 {
                    bail!("indexer down");
                }
                Ok((1..rounds).collect::<Vec<u32>>())
            },
            |found| found.len() >= 2,
        )
        .expect("ready");
        assert_eq!((rounds, found), (3, vec![1, 2]));
    }

    #[test]
    fn index_until_times_out_with_the_last_error() {
        let error = index_until::<u32>(
            Duration::ZERO,
            "numbers",
            || bail!("indexer down"),
            |_| true,
        )
        .expect_err("timeout");
        assert_eq!(
            format!("{error:#}"),
            "timed out discovering numbers: indexer down"
        );
        let error = index_until(Duration::ZERO, "numbers", || Ok(vec![1u32]), |_| false)
            .expect_err("timeout");
        assert_eq!(format!("{error:#}"), "timed out discovering numbers");
    }

    /// Two events of one Solana transaction are both scanned.
    #[test]
    fn collect_tagged_scans_multiple_events_in_one_transaction() {
        let fixture = deposit_fixture();
        let [delivery_tx, payment_tx] = fixture.txs.clone();
        let tag = fixture.terms.dvp_authority().expect("pda").0.to_bytes();
        let position = (delivery_tx.slot, delivery_tx.tx_signature);
        let indexer = FixtureIndexer {
            txs: vec![
                ShieldedTransaction {
                    event_index: Some(0),
                    ..delivery_tx
                },
                ShieldedTransaction {
                    slot: position.0,
                    tx_signature: position.1,
                    event_index: Some(1),
                    ..payment_tx
                },
            ],
        };
        let scanned = collect_tagged(tag, &indexer, |tx| Ok([tx.event_index])).expect("collect");
        assert_eq!(scanned, vec![Some(0), Some(1)]);
    }

    #[test]
    fn collect_tagged_deduplicates_overlapping_transactions() {
        let fixture = deposit_fixture();
        let tag = fixture.terms.dvp_authority().expect("pda").0.to_bytes();
        let indexer = FixtureIndexer {
            txs: fixture.txs.to_vec(),
        };
        let signatures =
            collect_tagged(tag, &indexer, |tx| Ok([tx.tx_signature])).expect("collect");
        assert_eq!(signatures, fixture.txs.map(|tx| tx.tx_signature));
    }
}

#[cfg(test)]
mod pagination_tests {
    use super::*;
    use std::{collections::VecDeque, sync::Mutex};
    use zolana_client::{
        rpc::GetShieldedTransactionsByNullifiersResponse, ClientError, Context,
        GetShieldedTransactionsByTagsResponse, IndexerRpcConfig, PaginationToken,
    };

    struct Pages(
        Mutex<
            VecDeque<(
                Option<PaginationToken>,
                GetShieldedTransactionsByTagsResponse,
            )>,
        >,
    );

    impl Rpc for Pages {
        fn get_shielded_transactions_by_tags(
            &self,
            _tags: Vec<[u8; 32]>,
            token: Option<PaginationToken>,
            _limit: Option<u32>,
            filters: HistoryFilters,
            _config: Option<IndexerRpcConfig>,
        ) -> Result<GetShieldedTransactionsByTagsResponse, ClientError> {
            assert_eq!(filters, HistoryFilters::default());
            let (expected, page) = self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected request");
            assert_eq!(token, expected);
            Ok(page)
        }

        fn get_shielded_transactions_by_nullifiers(
            &self,
            tags: Vec<[u8; 32]>,
            token: Option<PaginationToken>,
            limit: Option<u32>,
            filters: HistoryFilters,
            config: Option<IndexerRpcConfig>,
        ) -> Result<GetShieldedTransactionsByNullifiersResponse, ClientError> {
            self.get_shielded_transactions_by_tags(tags, token, limit, filters, config)
        }
    }

    fn pages(non_advancing: bool) -> Pages {
        let token = PaginationToken::new(1, Default::default());
        let page = |pagination_token| GetShieldedTransactionsByTagsResponse {
            context: Context {
                slot: 2,
                block_time: 0,
            },
            output_tree_id: Some(0),
            data: Vec::new(),
            pagination_token,
        };
        Pages(Mutex::new(VecDeque::from([
            (None, page(Some(token))),
            (Some(token), page(non_advancing.then_some(token))),
        ])))
    }

    fn collect(indexer: &Pages) -> Result<Vec<()>> {
        collect_tagged([0; 32], indexer, |_| Ok(Vec::new()))
    }

    #[test]
    fn nullifier_queries_follow_empty_pages_and_reject_non_advancing_tokens() {
        let indexer = pages(false);
        assert!(spent_nullifiers(&indexer, &[[1; 32]])
            .expect("complete")
            .is_empty());
        assert!(indexer.0.lock().unwrap().is_empty());
        let error = spent_nullifiers(&pages(true), &[[1; 32]]).expect_err("invalid page");
        assert!(error.to_string().contains("invalid pagination response"));
    }

    #[test]
    fn follows_empty_pages_to_the_end() {
        let indexer = pages(false);
        assert!(collect(&indexer).expect("complete").is_empty());
        assert!(indexer.0.lock().unwrap().is_empty());
    }

    #[test]
    fn rejects_non_advancing_tokens() {
        let error = collect(&pages(true)).expect_err("invalid page");
        assert!(error.to_string().contains("invalid pagination response"));
    }
}
