/* WARNING: Script requires that SQLITE_DBCONFIG_DEFENSIVE be disabled */
PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE `project` (
          `id` text PRIMARY KEY,
          `worktree` text NOT NULL,
          `vcs` text,
          `name` text,
          `icon_url` text,
          `icon_url_override` text,
          `icon_color` text,
          `time_created` integer NOT NULL,
          `time_updated` integer NOT NULL,
          `time_initialized` integer,
          `sandboxes` text NOT NULL,
          `commands` text
        );
INSERT INTO project VALUES('global','/home/user/rec/oproj','git',NULL,NULL,NULL,NULL,1794225453318,1794225482676,NULL,'[]',NULL);
CREATE TABLE `message` (
          `id` text PRIMARY KEY,
          `session_id` text NOT NULL,
          `time_created` integer NOT NULL,
          `time_updated` integer NOT NULL,
          `data` text NOT NULL,
          CONSTRAINT `fk_message_session_id_session_id_fk` FOREIGN KEY (`session_id`) REFERENCES `session`(`id`) ON DELETE CASCADE
        );
INSERT INTO message VALUES('msg_1c02bbaed001LdjLBB1d1k7kLZ','ses_e3fd4455affeV9XcP98idDG6B9',1794225453806,1794225455221,'{"role":"user","time":{"created":1794225453806},"agent":"build","model":{"providerID":"mock","modelID":"mock-model"},"summary":{"diffs":[{"file":"notes.txt","patch":"Index: notes.txt\n===================================================================\n--- notes.txt\t\n+++ notes.txt\t\n@@ -0,0 +1,1 @@\n+imported\n","additions":1,"deletions":0,"status":"added"}]}}');
INSERT INTO message VALUES('msg_1c02bbd0f001abTnpkk6wBDoBy','ses_e3fd4455affeV9XcP98idDG6B9',1794225454351,1794225455173,'{"parentID":"msg_1c02bbaed001LdjLBB1d1k7kLZ","role":"assistant","mode":"build","agent":"build","path":{"cwd":"/home/user/rec/oproj","root":"/home/user/rec/oproj"},"cost":0,"tokens":{"total":15,"input":10,"output":5,"reasoning":0,"cache":{"write":0,"read":0}},"modelID":"mock-model","providerID":"mock","time":{"created":1794225454351,"completed":1794225455172},"finish":"tool-calls"}');
INSERT INTO message VALUES('msg_1c02bc047001mEte23GKtn4dT2','ses_e3fd4455affeV9XcP98idDG6B9',1794225455175,1794225455249,'{"parentID":"msg_1c02bbaed001LdjLBB1d1k7kLZ","role":"assistant","mode":"build","agent":"build","path":{"cwd":"/home/user/rec/oproj","root":"/home/user/rec/oproj"},"cost":0,"tokens":{"total":15,"input":10,"output":5,"reasoning":0,"cache":{"write":0,"read":0}},"modelID":"mock-model","providerID":"mock","time":{"created":1794225455175,"completed":1794225455247},"finish":"stop"}');
INSERT INTO message VALUES('msg_1c02c2c72001lAsmyKca0FypYN','ses_e3fd4455affeV9XcP98idDG6B9',1794225482866,1794225483246,'{"role":"user","time":{"created":1794225482866},"agent":"build","model":{"providerID":"mock","modelID":"mock-model"},"summary":{"diffs":[]}}');
INSERT INTO message VALUES('msg_1c02c2dd4001McIH68tDzBO1iU','ses_e3fd4455affeV9XcP98idDG6B9',1794225483220,1794225483624,'{"parentID":"msg_1c02c2c72001lAsmyKca0FypYN","role":"assistant","mode":"build","agent":"build","path":{"cwd":"/home/user/rec/oproj","root":"/home/user/rec/oproj"},"cost":0,"tokens":{"total":15,"input":10,"output":5,"reasoning":0,"cache":{"write":0,"read":0}},"modelID":"mock-model","providerID":"mock","time":{"created":1794225483220,"completed":1794225483623},"finish":"stop"}');
CREATE TABLE `part` (
          `id` text PRIMARY KEY,
          `message_id` text NOT NULL,
          `session_id` text NOT NULL,
          `time_created` integer NOT NULL,
          `time_updated` integer NOT NULL,
          `data` text NOT NULL,
          CONSTRAINT `fk_part_message_id_message_id_fk` FOREIGN KEY (`message_id`) REFERENCES `message`(`id`) ON DELETE CASCADE
        );
INSERT INTO part VALUES('prt_1c02bbaf4001ShNo6Fi5PDb1N1','msg_1c02bbaed001LdjLBB1d1k7kLZ','ses_e3fd4455affeV9XcP98idDG6B9',1794225453817,1794225453818,'{"type":"text","text":"\"Please use a tool to write notes.txt\""}');
INSERT INTO part VALUES('prt_1c02bbfae0014UjIt1lp63bLmJ','msg_1c02bbd0f001abTnpkk6wBDoBy','ses_e3fd4455affeV9XcP98idDG6B9',1794225455022,1794225455024,'{"snapshot":"4b825dc642cb6eb9a060e54bf8d69288fbee4904","type":"step-start"}');
INSERT INTO part VALUES('prt_1c02bbfb2001hl7R3DmKita2L0','msg_1c02bbd0f001abTnpkk6wBDoBy','ses_e3fd4455affeV9XcP98idDG6B9',1794225455026,1794225455103,'{"type":"tool","tool":"bash","callID":"call_dcdb1aee2611486c","state":{"status":"completed","input":{"command":"echo imported > notes.txt && cat notes.txt"},"output":"imported\n","metadata":{"output":"imported\n","exit":0,"truncated":false},"title":"echo imported > notes.txt && cat notes.txt","time":{"start":1794225455038,"end":1794225455102}}}');
INSERT INTO part VALUES('prt_1c02bc030001fJm7ttC9nAyEP9','msg_1c02bbd0f001abTnpkk6wBDoBy','ses_e3fd4455affeV9XcP98idDG6B9',1794225455152,1794225455153,'{"reason":"tool-calls","snapshot":"56a6e441c911de0c2831d994704ccbc6e6bb677d","type":"step-finish","tokens":{"total":15,"input":10,"output":5,"reasoning":0,"cache":{"write":0,"read":0}},"cost":0}');
INSERT INTO part VALUES('prt_1c02bc041001XFx41thE5M38jS','msg_1c02bbd0f001abTnpkk6wBDoBy','ses_e3fd4455affeV9XcP98idDG6B9',1794225455170,1794225455171,'{"type":"patch","hash":"4b825dc642cb6eb9a060e54bf8d69288fbee4904","files":["/home/user/rec/oproj/notes.txt"]}');
INSERT INTO part VALUES('prt_1c02bc065001LbAralj6P0jjIZ','msg_1c02bc047001mEte23GKtn4dT2','ses_e3fd4455affeV9XcP98idDG6B9',1794225455205,1794225455206,'{"snapshot":"56a6e441c911de0c2831d994704ccbc6e6bb677d","type":"step-start"}');
INSERT INTO part VALUES('prt_1c02bc067001tEmmfJlMLhbaPU','msg_1c02bc047001mEte23GKtn4dT2','ses_e3fd4455affeV9XcP98idDG6B9',1794225455207,1794225455209,'{"type":"text","text":"Wrote notes.txt. Should I also add a test for it?","time":{"start":1794225455207,"end":1794225455209}}');
INSERT INTO part VALUES('prt_1c02bc07c001tNTho4BahEjJ1i','msg_1c02bc047001mEte23GKtn4dT2','ses_e3fd4455affeV9XcP98idDG6B9',1794225455229,1794225455236,'{"reason":"stop","snapshot":"56a6e441c911de0c2831d994704ccbc6e6bb677d","type":"step-finish","tokens":{"total":15,"input":10,"output":5,"reasoning":0,"cache":{"write":0,"read":0}},"cost":0}');
INSERT INTO part VALUES('prt_1c02c2c74001StjXAlSZuyd3xt','msg_1c02c2c72001lAsmyKca0FypYN','ses_e3fd4455affeV9XcP98idDG6B9',1794225482871,1794225482872,'{"type":"text","text":"\"And a second question?\""}');
INSERT INTO part VALUES('prt_1c02c2f41001bUBW5875izVHsj','msg_1c02c2dd4001McIH68tDzBO1iU','ses_e3fd4455affeV9XcP98idDG6B9',1794225483585,1794225483588,'{"snapshot":"56a6e441c911de0c2831d994704ccbc6e6bb677d","type":"step-start"}');
INSERT INTO part VALUES('prt_1c02c2f450017XZX7BCXXqwUFa','msg_1c02c2dd4001McIH68tDzBO1iU','ses_e3fd4455affeV9XcP98idDG6B9',1794225483589,1794225483595,'{"type":"text","text":"Mock reply: I can see 2 user message(s) so far.","time":{"start":1794225483589,"end":1794225483594}}');
INSERT INTO part VALUES('prt_1c02c2f5b001HBbvR37RUeuF88','msg_1c02c2dd4001McIH68tDzBO1iU','ses_e3fd4455affeV9XcP98idDG6B9',1794225483611,1794225483612,'{"reason":"stop","snapshot":"56a6e441c911de0c2831d994704ccbc6e6bb677d","type":"step-finish","tokens":{"total":15,"input":10,"output":5,"reasoning":0,"cache":{"write":0,"read":0}},"cost":0}');
CREATE TABLE `session` (
          `id` text PRIMARY KEY,
          `project_id` text NOT NULL,
          `workspace_id` text,
          `parent_id` text,
          `slug` text NOT NULL,
          `directory` text NOT NULL,
          `path` text,
          `title` text NOT NULL,
          `version` text NOT NULL,
          `share_url` text,
          `summary_additions` integer,
          `summary_deletions` integer,
          `summary_files` integer,
          `summary_diffs` text,
          `metadata` text,
          `cost` real DEFAULT 0 NOT NULL,
          `tokens_input` integer DEFAULT 0 NOT NULL,
          `tokens_output` integer DEFAULT 0 NOT NULL,
          `tokens_reasoning` integer DEFAULT 0 NOT NULL,
          `tokens_cache_read` integer DEFAULT 0 NOT NULL,
          `tokens_cache_write` integer DEFAULT 0 NOT NULL,
          `revert` text,
          `permission` text,
          `agent` text,
          `model` text,
          `time_created` integer NOT NULL,
          `time_updated` integer NOT NULL,
          `time_compacting` integer,
          `time_archived` integer,
          CONSTRAINT `fk_session_project_id_project_id_fk` FOREIGN KEY (`project_id`) REFERENCES `project`(`id`) ON DELETE CASCADE
        );
INSERT INTO session VALUES('ses_e3fd4455affeV9XcP98idDG6B9','global',NULL,NULL,'calm-knight','/home/user/rec/oproj','','Mock reply: I can see 2 user message(s) so far.','1.19.5',NULL,0,0,0,NULL,NULL,0.0,30,15,0,0,0,NULL,'[{"permission":"question","pattern":"*","action":"deny"},{"permission":"plan_enter","pattern":"*","action":"deny"},{"permission":"plan_exit","pattern":"*","action":"deny"}]','build','{"id":"mock-model","providerID":"mock","variant":"default"}',1794225453734,1794225483628,NULL,NULL);
COMMIT;
