Fixed: A DSH model error could leave a thread running indefinitely. Selecting a
  working model now lets waiting messages continue once the session is verified,
  without resending the failed turn. If the native fork point is unreliable,
  Fork uses the saved conversation instead.
