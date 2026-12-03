# Gebruikersacties in Kaartenjager

Kaartenjager heeft één browserapp voor telefoon en desktop, plus een CLI. Ze delen dezelfde SQLite-database. Discord is een meldkanaal, geen scherm om opdrachten te geven.

| ID | Browser | CLI en Discord |
|---|---|---|
| `review.queue` | Zet een advertentie klaar in Inbox, Volglijst of Archief. Lees de werkelijke status en opgeslagen oordelen. | `reviews pending`, `reviews take` en `reviews answer` verwerken dezelfde rij. Geen Discord-wekbericht. |
| `scan.run` | «Nu zoeken» start de scanner; de kop meldt de laatste ronde. | `run` loopt ook via één timer. De scanner stuurt een topvondst luid en een ingestelde goede deal stil naar Discord. |
| `price.apply` | De bestaande prijzen blijven zichtbaar. Geen prijsvoorstelknop. | `config apply --from` keurt en past het voorstel toe. De eigenaar beslist welke prijzen worden voorgesteld. |

De actuele verandering en toets per actie staan in [de checklist voor zelfstandig zoeken](../phases/standalone-scan.md). Geen andere meldingen, app-routes of prijsafhandeling op telefoon dan op desktop.
