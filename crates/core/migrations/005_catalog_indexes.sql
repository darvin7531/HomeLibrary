-- Support title-ordered traversal without changing canonical catalog order.
CREATE INDEX work_title_id ON work(title,id);
CREATE INDEX edition_work_id_id ON edition(work_id,id);
