# Prices and cost limits

Code Arena knows no price by itself: it has no table of them, and with none written it shows no cost. You write what
your models cost, and from then on each answer says what it came to, and a run or a goal can be given a limit in
money.

## Your prices

In your own `settings.json` (a project's file cannot set them: it must not say what your account pays, nor lift a
limit with a price of zero):

```json
{
  "models.prices": {
    "currency": "$",
    "models": {
      "hosted:big": { "input": 1.25, "cached": 0.125, "output": 10 },
      "hosted:*": { "input": 1.25, "output": 10 },
      "local:*": { "input": 0, "output": 0 }
    }
  }
}
```

- Prices are per million tokens, zero or more, with at most six decimals. `input` and `output` are needed; `cached` is
  input the provider read from its cache, and is priced as `input` where you leave it out. **0 is a price**: a model
  that costs nothing is one you say so of.
- A model is named as the model list has it (`provider:model` for your own providers). A `*` at the end stands for
  every name that starts so. A model's own name wins over a `*`, and a longer start over a shorter one.
- `currency` is a label of up to eight characters (`$` where there is none), one for all prices. Nothing is converted:
  a change of it changes what is said from then on, and turns in two currencies are not added up.
- An entry that does not hold (a price missing, below zero, a word) is passed over alone and said: its model then has
  no price.

A price written while a session runs holds from its next request. What was counted before stays as it was.

## What a cost holds

The cost of a turn is all the session asked since the turn before: the model's own requests, its sub-agents',
summaries, the second reading of a plan, reviews, a commit's message, the note for the memory. The tokens shown beside
it are the turn's own as before, so a turn with sub-agents can cost more than its tokens alone would. It is shown
under the answer in the terminal, the window and the page, by `/cost` and `/stats`, in `code-arena stats` and the
Metrics view, and in the result of `-p --output json` as `cost`, with its `currency`.

It is kept with the turn on this machine as the optional fields `cost`, `currency` and `cost_approx`. A turn that
asked a model with no price has no cost: it is "not known", not the sum of the rest. A sum over many turns is of those
whose cost is known, and `code-arena stats` says how many of them that is ("$0.30 for 2 of 3 turns").

Sums are made in whole numbers of a millionth of a millionth, so nothing is lost or gained by adding many small ones.

**An estimate is marked** (`about`, `~`, `cost_approx: true`). It is used where a provider says no token counts, and
for a request that was stopped or broke off after it was sent (each try of it): the tokens are then counted from the characters, three
and a half to a token. A model that thinks without showing it costs more than such an estimate.

What is not in it:

- what a provider charges beside tokens (searches, pictures, storage), a dearer price for writing its cache, and
  discounts by the hour or by the batch;
- the editor's own code completion, which is asked as you type and belongs to no turn;
- the requests of a turn given to a provider's own app ([app-sources.md](app-sources.md)), which are its account's.

The provider's bill is what counts; this is what your prices make of the tokens it reported.

## A limit for a run: `--max-cost`

```sh
code-arena -p "fix the failing tests" --mode yolo --max-cost 2.50
```

Looked at before each request the run would send, whoever sends it: the model, a sub-agent, a summary, a second model,
a review. Once what was spent reaches the limit, nothing more is asked. The run ends with what it did so far, exit
code 4 and `exit_reason` `max_cost`. An answer that ends the work and passes the limit with its own request is a run
that completed.

**It can be passed by the requests on their way.** What a request costs is known once it is answered, so the last one,
or all of those that sub-agents have open at once, can go over the limit. A limit is where asking stops, not the most
you can be charged.

**With no price, there is no limit to hold**, so nothing is started: a run with `--max-cost` refuses when the model it
would use, or one that `agent.routes` gives a part of the work, has no price, and says which. A model that would come
in later is another matter. Under a limit:

- a fallback, a second model for a helper or a route's model with no price is passed over and named once (after the turn,
  where the request shows nothing by itself, as a note for the memory), and the work goes to the next that has one;
- a sub-agent whose definition names such a model is taken over by the session's model, and this is said;
- a session switched to such a model ends its turn with words that name it;
- a provider's app is not used as a source, since it does not say what it costs.

**A review of a request** takes the same limit: `code-arena review --pr 7 --max-cost 0.50` holds for its two passes
together. When the first one reaches it, its findings are printed and said to be unchecked
([review-requests.md](review-requests.md)).

## A limit for a goal: `--cost`

```
/goal make the tests pass --check cargo test --cost 5
code-arena -p "start with the parser" --goal "make the tests pass --check cargo test --cost 5"
```

It counts all that is asked while the goal is worked on, the goal's own check among it, over all its turns and after a
session is taken up again. Where it is reached the turn ends, the check runs once more (a command costs nothing; a
condition would have to be read by a model, and is not), and a goal that is not met ends as its other budgets end it.
With `-p` that is exit code 4 and `max_cost`. `--max-cost` works with `--goal` too, and holds for the run as a whole;
both can be given.

The fix of a failed check that `/pr watch` hands over while a goal is worked on counts toward the goal as well. Where the
limit cuts it short, the watch ends and the fix is neither committed nor offered. Following the checks asks no model.

A goal paused, cancelled or ended limits nothing any more: your next message is asked as ever.
