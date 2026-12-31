-- What a friend may use on a shared computer besides looking at it.
ALTER TABLE shares
	ADD COLUMN mouse BOOLEAN NOT NULL DEFAULT TRUE,
	ADD COLUMN keyboard BOOLEAN NOT NULL DEFAULT TRUE;
