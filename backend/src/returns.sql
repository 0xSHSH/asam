-- Use the previous observed quantity for each price interval. A balance change is
-- booked at the end of the interval, so incoming principal cannot become profit.
WITH history AS MATERIALIZED (
 SELECT id, taken_at, total_usd, holdings,
        lag(holdings) OVER observations AS previous,
        lag(taken_at) OVER observations AS prior_time
 FROM portfolio_snapshots WHERE user_id=$1 AND chain_id=$2
 WINDOW observations AS (ORDER BY taken_at,id)
), intervals AS MATERIALIZED (
 SELECT h.*,
   (SELECT sum((old->>'balance')::numeric *
          ((cur->>'price_usd')::numeric - (old->>'price_usd')::numeric))
    FROM jsonb_array_elements(previous) old
    JOIN jsonb_array_elements(holdings) cur
      ON (old->>'token_address') IS NOT DISTINCT FROM (cur->>'token_address')) AS gain,
   EXISTS (
     SELECT FROM jsonb_array_elements(previous) old WHERE NOT EXISTS (
      SELECT FROM jsonb_array_elements(holdings) cur
       WHERE (old->>'token_address') IS NOT DISTINCT FROM (cur->>'token_address')
         AND old->>'decimals'=cur->>'decimals' AND old->>'balance' IS NOT NULL
         AND old->>'price_usd' IS NOT NULL AND cur->>'price_usd' IS NOT NULL
     )
   ) OR jsonb_array_length(previous)<>jsonb_array_length(holdings) AS changed_assets,
   EXISTS (
    SELECT x->>'token_address',x->>'raw_balance' FROM jsonb_array_elements(holdings) x
    EXCEPT SELECT x->>'token_address',x->>'raw_balance' FROM jsonb_array_elements(previous) x
   ) AS changed_balance
 FROM history h
), latest AS (SELECT * FROM history ORDER BY taken_at DESC,id DESC LIMIT 1)
SELECT coalesce(jsonb_object_agg(label,CASE WHEN a.total_usd IS NOT NULL AND b.total_usd IS NOT NULL
 AND b.taken_at>now()-interval '30 minutes' AND a.taken_at<b.taken_at THEN
 (SELECT CASE WHEN bool_or(changed_assets) THEN NULL
              WHEN NOT bool_or(changed_balance) THEN (b.total_usd-a.total_usd)::text
              WHEN bool_and(gain IS NOT NULL AND total_usd IS NOT NULL AND taken_at-prior_time<=interval '30 minutes')
              THEN round(sum(gain),2)::text END
    FROM intervals WHERE taken_at>a.taken_at)
 END),'{}') FROM latest b
 CROSS JOIN (VALUES('1D',1),('7D',7),('30D',30),('90D',90),('ALL',0)) w(label,d)
 LEFT JOIN LATERAL (SELECT * FROM history WHERE d=0 OR taken_at BETWEEN b.taken_at-make_interval(days=>d)-interval '30 minutes' AND b.taken_at-make_interval(days=>d) ORDER BY CASE WHEN d=0 THEN taken_at END ASC,taken_at DESC LIMIT 1) a ON true
