use std::sync::{Weak, mpsc};

use faustx_core::{
    PriceCheckRequest,
    trade_client::{LISTINGS_PER_FETCH, TradeClient},
};
use futures::channel::mpsc::UnboundedSender;

use super::{Event, Job, JobError, Output, PricesOutput};

pub(super) fn spawn_trade(
    job: Job,
    trade: TradeClient,
    replies: Weak<mpsc::Sender<Job>>,
    events: &UnboundedSender<Event>,
) -> bool {
    let id = job.trade_request_id();
    let spawned = std::thread::Builder::new()
        .name("faustx-trade".into())
        .spawn(move || {
            let result = request_trade(&trade, job);
            if let Some(replies) = replies.upgrade() {
                drop(replies.send(Job::TradeResponse(id, result)));
            }
        });
    spawned.is_ok()
        || events
            .unbounded_send(Event::complete(
                id,
                Err(JobError::Detail("Trade worker unavailable".into())),
            ))
            .is_ok()
}

fn request_trade(client: &TradeClient, job: Job) -> Result<Output, JobError> {
    match job {
        Job::Leagues(game) => Ok(Output::Leagues(
            game,
            client
                .fetch_leagues(game)?
                .into_iter()
                .map(|league| league.id)
                .collect(),
        )),
        Job::Prices(search, locale, _) => {
            let prices = client.search_request(
                &PriceCheckRequest {
                    query: search.query.clone(),
                    league: search.league.clone(),
                    result_locale: locale,
                    max_fetch: 10,
                    bypass_cache: false,
                },
                None,
            )?;
            Ok(Output::Prices(Box::new(PricesOutput {
                search,
                prices,
                history: Vec::new(),
                history_warning: None,
            })))
        }
        Job::FetchMorePrices {
            game,
            search_id,
            ids,
            locale,
            viscera_grade,
            ..
        } => {
            let listings = client.fetch_more_listings_with_grade(
                game,
                &search_id,
                &ids,
                locale,
                viscera_grade,
            )?;
            Ok(Output::MorePrices {
                search_id,
                listings,
                consumed: ids.len().min(LISTINGS_PER_FETCH),
            })
        }
        _ => Err(JobError::Detail("Unexpected Trade job".into())),
    }
}
