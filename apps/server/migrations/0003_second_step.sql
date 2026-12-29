-- Where an account has signed in with a code. Signing in there again only takes the password, for 90 days after the
-- last time. An IPv6 address is kept as its /64, because the rest changes all the time.
CREATE TABLE authorized_ips (
	id BINARY(16) PRIMARY KEY,
	user_id BINARY(16) NOT NULL,
	ip VARCHAR(45) NOT NULL,
	created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	last_login_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	UNIQUE KEY (user_id, ip),
	KEY (last_login_at),
	FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE
);

-- An authenticator app, which then replaces codes by email. The secret can't be hashed, because it makes the codes.
CREATE TABLE authenticators (
	user_id BINARY(16) PRIMARY KEY,
	secret VARBINARY(32) NOT NULL,
	-- Only once a code from the app was entered.
	confirmed BOOLEAN NOT NULL DEFAULT FALSE,
	-- The time step of the last used code. Each code works once.
	last_step BIGINT NOT NULL DEFAULT 0,
	created_at DATETIME(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3),
	FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE
);

CREATE TABLE recovery_codes (
	user_id BINARY(16) NOT NULL,
	code_hash BINARY(32) NOT NULL,
	PRIMARY KEY (user_id, code_hash),
	FOREIGN KEY (user_id) REFERENCES authenticators (user_id) ON DELETE CASCADE
);

ALTER TABLE email_codes MODIFY purpose ENUM('register', 'reset', 'login') NOT NULL;
ALTER TABLE attempts MODIFY kind ENUM('send', 'login', 'invite', 'code') NOT NULL;
