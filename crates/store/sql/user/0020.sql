-- User data, twentieth migration: how a session started. Builds on the third (the sessions).
--
-- The steps of its start with how long each took (`StartSteps`, JSON), shown over its first turn:
-- one start a session. NULL for a session that started without a first message
-- (`Engine::start_session`), an imported one, and those of before.
ALTER TABLE sessions ADD COLUMN start_steps TEXT;
