-- Used only by the topcoat_market example in a newly created database.
-- Keep the canonical world IDs so the normal metadata refresh can add the rest.
INSERT INTO region(name) VALUES ('North-America'),('Oceania');
INSERT INTO datacenter(name,region_id)
SELECT CASE name WHEN 'Oceania' THEN 'Materia' ELSE 'Aether' END, id FROM region;
INSERT INTO world(id,name,datacenter_id)
SELECT w.id,w.name,dc.id FROM
    (VALUES (63,'Gilgamesh'),(54,'Faerie'),(73,'Adamantoise'),(79,'Cactuar'),(22,'Bismarck')) w(id,name)
JOIN datacenter dc ON dc.name=CASE w.id WHEN 22 THEN 'Materia' ELSE 'Aether' END;

INSERT INTO retainer(world_id,name,retainer_city_id)
SELECT id, 'Fixture'||id||'_'||n, 1
FROM world CROSS JOIN generate_series(1,45) n ORDER BY id,n;
INSERT INTO unknown_final_fantasy_character(name)
SELECT 'Buyer '||n FROM generate_series(1,33) n;

-- Dense home listings, a lighter data center book, a sparse home for the
-- partial recipe checks, and cheaper NQ offers on a connected region.
-- The ID range includes gaps and unmarketable game records on purpose.
WITH items AS (
    SELECT i,
        CASE WHEN i<20 THEN 10
             WHEN i=1496 THEN 150000  -- high listing against a 100 gil sale
             WHEN i=2543 THEN 299
             WHEN i=5056 THEN 271
             WHEN i=5058 THEN 481
             WHEN i IN (9674,9681,9682,9684) THEN 170000+i
             WHEN i=44858 THEN 85010
             ELSE 31+i*62%12800 END home,
        CASE WHEN i<20 THEN 10
             WHEN i=1496 THEN 150000
             WHEN i=2543 THEN 299
             WHEN i=5056 THEN 153
             WHEN i=5058 THEN 279
             WHEN i=44858 THEN 85010
             ELSE 31+i*31%6400 END nearby
    FROM generate_series(1,53400) i WHERE i<>5057
), offers(w,i,hq,price,qty,seller) AS (
    SELECT 63,i,false,home,1+i%99,1+i%45 FROM items
    UNION ALL SELECT 63,i,true,home+CASE WHEN i<20 THEN 1 ELSE 97 END,1+i%99,1+i%45
        FROM items WHERE i%5=0
    UNION ALL SELECT 54,i,false,nearby,1+i%99,1+i%45 FROM items WHERE i<=13000 OR i=44858
    UNION ALL SELECT 79,i,false,nearby*CASE WHEN i%2=1 THEN 8 ELSE 13 END/10,3+i%7,1+i%45
        FROM items WHERE i BETWEEN 21 AND 1800
    UNION ALL SELECT 22,i,false,10+i%111,2+i%39,1+i%12 FROM items
        WHERE (i<=12000 OR i%3=0) AND i NOT IN (5056,5058)
    -- Repeated equal stacks and nearby HQ alternatives exercise basket ties.
    UNION ALL SELECT 79,5057,false,900,5,18 FROM generate_series(1,3)
    UNION ALL SELECT w,5057,hq,base+6*n+434*hq::int,2+n%10,18+n
        FROM (VALUES (63,866),(54,810),(73,887)) worlds(w,base)
        CROSS JOIN (VALUES (false),(true)) quality(hq) CROSS JOIN generate_series(0,20) n
)
INSERT INTO active_listing(world_id,item_id,hq,price_per_unit,quantity,retainer_id,timestamp)
SELECT w,i,hq,price,qty,r.id,(now() AT TIME ZONE 'UTC') - (i%178)*interval '1 minute'
FROM offers JOIN retainer r ON r.world_id=w AND r.name='Fixture'||w||'_'||seller
ORDER BY w,i,hq,price,seller;

-- Most recipes have no observed sale. A subset has recent trades at prices
-- different from the book. Thirteen transactions in thirty days expose
-- comparisons that accidentally rank by rounded daily sales.
WITH trades(w,i,hq,n,price,qty,age) AS (
    SELECT 63,i,hq,n,
        CASE WHEN i=1496 THEN 100 ELSE 90+i*93%19200+111*hq::int+n%3 END,
        n+1,120*n+i%60
    FROM generate_series(1,53400) i CROSS JOIN (VALUES (false),(true)) quality(hq)
    CROSS JOIN generate_series(1,6) n
    WHERE (i<=2250 OR i%157=0 OR i IN (5056,5058,44858)) AND (NOT hq OR i%9=0)
    UNION ALL SELECT 63,i,false,n,220000+i+n%7,8+n*2,n*80
        FROM (VALUES (9674),(9681),(9682),(9684)) projects(i) CROSS JOIN generate_series(1,13) n
    -- Aligned hours, two qualities, distinct sales volumes and price traces.
    UNION ALL SELECT w,5057,hq,n,
        960+328*hq::int+round(165*sin(n/15.0))::int+CASE WHEN w=54 THEN 3*(n%12)-47 ELSE 0 END,
        1+n%37,23*n
        FROM (VALUES (63),(54)) worlds(w) CROSS JOIN (VALUES (false),(true)) quality(hq)
        CROSS JOIN generate_series(1,585) n
)
INSERT INTO sale_history(world_id,sold_item_id,hq,price_per_item,quantity,sold_date,buying_character_id)
SELECT w,i,hq,price,qty,(now() AT TIME ZONE 'UTC') - age*interval '1 minute',c.id
FROM trades JOIN unknown_final_fantasy_character c ON c.name='Buyer '||(1+(n+i)%33)
ORDER BY w,hq,i,n;
