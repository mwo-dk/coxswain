// Only for Coxswain's own tests, under the read `switch-tests`, which plugin.toml does not name: no
// installed copy of the sample ever runs it. Leave it out of a plugin of your own. It counts the
// views Coxswain asks for after a switch, in the table's status (a press of `count` draws it), and
// answers a switch wrongly on purpose: the press `no-view` with no view at all, the message
// `blocks-with-web` with blocks that hold a web block. Coxswain must refuse both.
import { Reply, ViewBuilder, note, split } from "coxswain-plugin";

/** The sample's class `Table`, with the above. */
export function withSwitchTests(Table) {
  return class SwitchTests extends Table {
    switched = 0;
    answer = undefined;

    event(e) {
      this.answer = undefined;
      const press = e.tag === "press" ? e.val[0] : undefined;
      if (press === "count") {
        super.event(e);
        return Reply.View;
      }
      if (press === "no-view") {
        this.answer = "no view";
        return super.event({ tag: "press", val: ["web", undefined] });
      }
      if (e.tag === "message" && e.val === "blocks-with-web") {
        this.answer = "web in blocks";
        return super.event({ tag: "message", val: "blocks" });
      }
      return super.event(e);
    }

    view() {
      let answer;
      if (this.asked !== undefined) {
        // The view Coxswain asks for after taking a switch.
        this.switched++;
        answer = this.answer;
        this.answer = undefined;
      }
      const v = super.view();
      if (answer === "no view") return answer;
      if (answer === "web in blocks") {
        const b = new ViewBuilder("CSV");
        const root = b.block(0, 0, split(false));
        b.child(root, "", 1, 0, note("blocks"));
        b.child(root, "", 3, 0, { tag: "web", val: { entry: "index.html", serves: [] } });
        return b.finish();
      }
      if (!this.web) v.status += `, switched ${this.switched} times`;
      return v;
    }
  };
}
